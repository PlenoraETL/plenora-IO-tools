//! driver-csv — CSV ⇄ `RecordBatch`. La geometria è dichiarata via
//! `format_options`: `x_column`+`y_column` (Point XY) oppure `wkt_column`
//! (WKT XY/XYZ/XYM/XYZM). CSV non porta CRS: `assume_crs` è obbligatorio
//! (`PRODUCT.md § CRS`).
//!
//! Lettura **streaming**: il parser conserva i campi e i bit di quoting del
//! record corrente; gli attributi sono letti come `&str`. Pass-1 (`open`)
//! inferisce i tipi con memoria O(colonne + record), senza conservare le righe;
//! pass-2 è un thread che produce `RecordBatch` da `batch_target` righe via canale
//! con backpressure → memoria O(batch). Geometria diretta a WKB, attributi in
//! builder tipizzati (niente intermedio `serde_json::Value`). Scrittura streaming
//! per righe (niente buffering dei batch).
#![forbid(unsafe_code)]

use plenora_io_core::crs_evidence;

#[cfg(test)]
use plenora_io_model::contract::DataContract;

use driver_common::inferred_columns::InferredColumns;

use driver_common::csv_wire as wire;
use plenora_io_core::options::FormatOptions;
use plenora_io_core::{SourceData, SourceReader};
use serde_json::Value as JsonValue;
use std::fmt::Write as _;

use std::collections::{BTreeSet, HashSet};
use std::fs::File;

use std::sync::Arc;

use arrow_array::builder::BinaryBuilder;
use arrow_array::{Array, BinaryArray, RecordBatch};
#[cfg(test)]
use arrow_array::{BooleanArray, Float64Array, Int64Array, StringArray};
use arrow_schema::{Field, Schema, SchemaRef};

use driver_common::tabular_geometry::{self, TabularGeometry};
use driver_common::wkt_lossless::{format_wkt_into, parse_wkt_bounded};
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
use plenora_io_core::loss_table::{self, NativeDriver};

use plenora_io_core::publish::StagedFile;
use plenora_io_core::request::ReadRequest;
use plenora_io_core::{with_write_validation, WritePlan};
use plenora_io_model::contract::{
    CoordinateDimensions, FieldId, GeometryColumnContract, GeometryType, LayerContract, LayerId,
};
use plenora_io_model::crs::CrsResolution;
use plenora_io_model::proposte::Proposte;

/// Il resoconto nativo delle perdite di partenza: la tabella delle colonne
/// geometriche. Le osservazioni sulle coordinate XY le aggiunge la passata di
/// inferenza, che percorre gli stessi record.
fn native_read_loss(headers: &[String], geom: Option<GeomSpec>) -> LossReport {
    let columns: Vec<_> = match geom {
        Some(GeomSpec::Wkt(i)) => vec![i],
        Some(GeomSpec::Xy(x, y)) => vec![x, y],
        None => vec![],
    };
    // infer_types accepts a scalar type only when every non-null token is
    // reconstructed exactly (including quoting). A type inferred without a
    // value change is not a loss; incompatible tokens stay Utf8.
    loss_table::tabular_geometry_report(
        NativeDriver::Csv,
        headers,
        &columns,
        matches!(geom, Some(GeomSpec::Xy(_, _))),
        0,
    )
}

use plenora_io_model::geometry::with_geometry_contract_metadata;
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::wkb::{
    decode_wkb, encode_wkb_into_bounded, WkbCoordinate, WkbFlavor, WkbGeometry, WkbValue,
};
use plenora_io_model::{NumeroStrutturale, PlenoraIoError, PublicMessage, Result};

const GEOMETRY: &str = "geometry";

fn err(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("csv", reason)
}

use plenora_io_core::registry::descrittori::csv::DESCRIPTOR;

pub struct CsvDriver;

/// Il separatore dichiarato, o la virgola se non e' dichiarato.
///
/// Prima prendeva il **primo byte** di qualunque stringa: `delimiter=";;"`
/// diventava `;` e `delimiter=""` diventava `,`, entrambi in silenzio. Lo
/// schema ammette ora esattamente un carattere ASCII, e questa funzione
/// restituisce quel carattere o niente — non un byte pescato da una stringa
/// piu' lunga. Il `None` finale e' irraggiungibile dopo la validazione, e
/// resta perche' la funzione non deve dipendere dall'averla eseguita.
fn delimiter(opts: &std::collections::BTreeMap<String, String>) -> Option<u8> {
    let dichiarato = FormatOptions::new(&DESCRIPTOR, opts).text("delimiter")?;
    let mut byte = dichiarato.bytes();
    match (byte.next(), byte.next()) {
        (Some(uno), None) if uno.is_ascii() && !b"\"\r\n".contains(&uno) => Some(uno),
        _ => None,
    }
}

/// Risolve le colonne geometriche dichiarate nelle opzioni contro
/// l'intestazione del file.
///
/// I nomi delle colonne **non entrano nei messaggi**. Sono valori d'opzione, e
/// l'unico testo runtime che S9 ammette e' il token bounded coniato dal
/// validatore centrale: qui non c'e', perche' `wkt_column`, `x_column` e
/// `y_column` sono dichiarate `ValoreAmmesso::Testo` — lo schema le accetta, e
/// il rifiuto nasce dopo, dal confronto con l'intestazione di **questo** file.
///
/// E' una perdita diagnostica reale, e il report di perdita la porta.
fn colonne_geometriche(
    headers: &[String],
    format_options: &std::collections::BTreeMap<String, String>,
) -> Result<(Option<GeomSpec>, HashSet<usize>)> {
    Ok(
        match tabular_geometry::select(
            headers,
            format_options,
            "csv: wkt_column esclude x_column e y_column; dichiarare una sola geometria",
            Ok,
        )? {
            TabularGeometry::None => (None, HashSet::new()),
            TabularGeometry::Wkt(i) => (Some(GeomSpec::Wkt(i)), HashSet::from([i])),
            TabularGeometry::Xy(x, y) => (Some(GeomSpec::Xy(x, y)), HashSet::from([x, y])),
        },
    )
}

/// Errore per un separatore che la validazione avrebbe dovuto respingere.
fn delimiter_non_valido() -> PlenoraIoError {
    PlenoraIoError::redatto(
        plenora_io_model::IoErrorCode::Generic,
        plenora_io_model::ErrorCategory::InvalidConfiguration,
        plenora_io_model::ErrorPhase::Validate,
        plenora_io_model::RemoteEffect::None,
        plenora_io_model::RetryDisposition::Never,
        &PublicMessage::Curated(
            "csv: delimiter richiede un carattere ASCII diverso da virgolette, CR e LF",
        ),
    )
}

// Dominio chiuso: una nuova variante Arrow richiede una decisione e una prova.
const fn csv_attribute_type(data_type: &arrow_schema::DataType) -> bool {
    use arrow_schema::DataType;
    match data_type {
        DataType::Boolean
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64
        | DataType::Utf8
        | DataType::LargeUtf8
        | DataType::Date32
        | DataType::Date64
        | DataType::Timestamp(_, _)
        | DataType::Time32(arrow_schema::TimeUnit::Second | arrow_schema::TimeUnit::Millisecond)
        | DataType::Time64(
            arrow_schema::TimeUnit::Microsecond | arrow_schema::TimeUnit::Nanosecond,
        ) => true,
        DataType::Null
        | DataType::Float16
        | DataType::Utf8View
        | DataType::Binary
        | DataType::LargeBinary
        | DataType::FixedSizeBinary(_)
        | DataType::BinaryView
        | DataType::Time32(_)
        | DataType::Time64(_)
        | DataType::Duration(_)
        | DataType::Interval(_)
        | DataType::Decimal32(_, _)
        | DataType::Decimal64(_, _)
        | DataType::Decimal128(_, _)
        | DataType::Decimal256(_, _)
        | DataType::List(_)
        | DataType::LargeList(_)
        | DataType::FixedSizeList(_, _)
        | DataType::ListView(_)
        | DataType::LargeListView(_)
        | DataType::Struct(_)
        | DataType::Union(_, _)
        | DataType::Map(_, _)
        | DataType::Dictionary(_, _)
        | DataType::RunEndEncoded(_, _) => false,
    }
}

fn csv_reader(path: &SourceData, delim: u8) -> Result<wire::Reader<SourceReader>> {
    let file = path
        .open()
        .map_err(|_| err(&PublicMessage::Curated("apertura del CSV fallita")))?;
    let mut reader = wire::Reader::new(file, delim);
    let mut header = csv::StringRecord::new();
    reader.read_record(&mut header).map_err(wire::read_error)?;
    Ok(reader)
}

/// Il testo di un record e' UTF-8 senza NUL: il byte zero e' UTF-8 valido ma
/// non e' testo di una tabella (fino alla 11.x lo rifiutava la passata
/// strutturale, prima delle opzioni).
fn senza_nul(record: &csv::StringRecord) -> Result<()> {
    if record.iter().any(|cell| cell.contains('\0')) {
        return Err(err(&PublicMessage::Curated(
            "CSV non valido: richiesto testo UTF-8",
        )));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum GeomSpec {
    Wkt(usize),
    Xy(usize, usize),
}

impl FormatDriver for CsvDriver {
    fn descriptor(&self) -> &FormatDescriptor {
        &DESCRIPTOR
    }

    #[expect(
        clippy::too_many_lines,
        reason = "apertura con inferenza, rifiuto e proposte nello stesso flusso"
    )]
    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>> {
        let path = driver_common::structure::preflight_aperto(
            self.descriptor(),
            source,
            &mut opts,
            apri_file,
        )?;
        let delim = delimiter(&opts.format_options).ok_or_else(delimiter_non_valido)?;

        // Intestazione (nomi colonna).
        let headers: Vec<String> = {
            let file = path
                .open()
                .map_err(|_| err(&PublicMessage::Curated("apertura del CSV fallita")))?;
            let mut rdr = wire::Reader::new(file, delim);
            let mut first = csv::StringRecord::new();
            if !rdr.read_record(&mut first).map_err(wire::read_error)? {
                return Err(err(&PublicMessage::Curated("CSV vuoto")));
            }
            senza_nul(&first)?;
            first.iter().map(str::to_owned).collect()
        };

        let (geom, geom_cols) = colonne_geometriche(&headers, &opts.format_options)?;

        // Una sola passata di inferenza sui record: tipi degli attributi,
        // dimensioni e tipi della colonna WKT, osservazioni sulle coordinate
        // XY (RAM O(ncol), nessuna String per cella).
        let quote = QuoteInferenza::from_read_options(&opts);
        let Inferenza {
            attrs,
            geometria,
            loss,
        } = inferisci(&path, delim, &headers, geom, &geom_cols, quote, &|| {
            opts.ensure_active()
        })?;

        // Una geometria dichiarata senza CRS non ferma l'apertura: il layer si
        // descrive con lo schema inferito e non si legge, con il codice stabile
        // `CrsRequired`. Una sorgente senza geometria dichiarata riceve le
        // colonne che potrebbero dichiararla, come proposte.
        let mut rifiuto = None;
        let mut proposte = Proposte::default();
        let geometry_contract = if let Some(geom) = geom {
            let (dimensions, geometry_types) = match geom {
                GeomSpec::Wkt(_) => geometria.ok_or_else(|| {
                    PlenoraIoError::contratto_redatto(&PublicMessage::Curated(
                        "inferenza CSV senza la geometria WKT dichiarata",
                    ))
                })?,
                GeomSpec::Xy(_, _) => (CoordinateDimensions::Xy, vec![GeometryType::Point]),
            };
            let crs_dichiarato = if let Some(crs) = opts.assume_crs.clone() {
                // Il genere con la regola comune dei driver: prima un elenco
                // proprio, che distingueva le maiuscole (`epsg:4326` era
                // ignoto) e non conosceva `EPSG:3857`.

                // L'ordine memorizzato lo dichiara la richiesta (GEO-002):
                // con `x_column`/`y_column` la x e' l'est, e i valori escono
                // (x, y). Una colonna WKT non fissa l'ordine e la richiesta
                // non lo dice: il produttore non lo sa, e dichiara `unknown`.
                CrsResolution::from(crs_evidence::resolve(
                    Some(crs),
                    None,
                    None,
                    DESCRIPTOR.id(),
                    matches!(geom, GeomSpec::Xy(_, _)),
                )?)
            } else {
                let mut errore = plenora_io_model::error_table::Situation::CrsRequired.error();
                errore.driver = Some("csv".to_owned());
                rifiuto = Some(errore);
                CrsResolution::Missing
            };
            let mut geometry_contract =
                GeometryColumnContract::wkb_xy(FieldId(0), GEOMETRY, crs_dichiarato, true);
            geometry_contract.dimensions = dimensions;
            geometry_contract.set_exact_geometry_types(geometry_types);
            let native_encoding = match geom {
                GeomSpec::Wkt(_) => "wkt",
                GeomSpec::Xy(_, _) => "xy_columns",
            };
            geometry_contract.native_metadata.insert(
                "csv.geometry_encoding".to_owned(),
                native_encoding.to_owned(),
            );
            Some(geometry_contract)
        } else {
            proposte.geometry = driver_common::proposte_geometria(
                &attrs
                    .iter()
                    .map(|(ci, ct)| {
                        (
                            headers[*ci].as_str(),
                            driver_common::ClasseColonna::di(&ct.arrow_data_type()),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
            None
        };
        let mut fields = Vec::new();
        if let Some(geometry) = &geometry_contract {
            fields.push(with_geometry_contract_metadata(
                &driver_common::geometry_field_opzionale(GEOMETRY, geometry.crs.id()),
                geometry,
            ));
        }
        for (ci, ct) in &attrs {
            fields.push(Field::new(&headers[*ci], ct.arrow_data_type(), true));
        }
        let schema: SchemaRef = Arc::new(Schema::new(fields));
        let contract = driver_common::schema_assembly::contract(schema, geometry_contract);
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            // Motivo fallback: Nome diagnostico stabile quando la sorgente non offre un nome UTF-8.
            .unwrap_or("layer")
            .to_owned();
        plenora_io_core::with_read_budget(
            Box::new(CsvDataset {
                loss,
                path,
                delim,
                geom,
                wkb_limits: opts.wkb_limits(),
                attrs,
                layers: vec![LayerContract {
                    id: LayerId(0),
                    name,
                    contract,
                }],
                rifiuto,
                proposte,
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
        self.validate_plan(plan, opts)?;
        for layer in &plan.layers {
            for field in layer.contract.schema.fields() {
                if plenora_io_model::geometry::is_geometry_field(field)
                    || layer
                        .contract
                        .geometry
                        .as_ref()
                        .is_some_and(|g| g.name == *field.name())
                {
                    continue;
                }
                if !csv_attribute_type(field.data_type()) {
                    return Err(plenora_io_core::capabilities::unsupported_arrow_type(
                        field.data_type(),
                    ));
                }
            }
        }
        let path = self.prepare_sink(sink)?;
        if plan.layers.len() != 1 {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated("CSV: un solo layer per file"),
            ));
        }
        // Prima: `matches!(..., Some("xy"))`, cioe' qualunque valore diverso
        // da "xy" — compreso "XY", "WKB" o un refuso — significava WKT senza
        // dirlo. Ora le due grafie ammesse sono trattate come due casi, e
        // l'assenza vale il default dichiarato nello schema.
        // Lo schema dichiara `geometry_encoding` come `Enumerato(&["wkt", "xy"])`:
        // `valida_opzioni` ha gia' respinto ogni altro valore, l'assenza vale il
        // default dichiarato.
        let xy = matches!(
            FormatOptions::new(&DESCRIPTOR, &opts.format_options).text("geometry_encoding"),
            Some("xy")
        );
        let staging = StagedFile::new(
            &path,
            opts.durable,
            opts.max_output_bytes(),
            opts.budget().context(),
        )?
        .for_dataset(*DESCRIPTOR.files())?;
        let writer = wire::Writer::new(
            staging.reopen()?,
            delimiter(&opts.format_options).ok_or_else(delimiter_non_valido)?,
        );
        with_write_validation(
            Box::new(CsvWriter {
                metadata_check: plenora_io_core::property_plan::NativeMetadataCheck::new(
                    plan, opts,
                ),
                loss: loss_table::native_write_report(NativeDriver::Csv, plan),
                staging,
                writer: Some(writer),
                xy,
                header_written: false,
                wkb_limits: opts.wkb_limits(),
            }),
            self.descriptor(),
            plan,
            opts,
        )
    }
}

// --- lettura streaming -----------------------------------------------------

struct CsvDataset {
    loss: LossReport,
    path: SourceData,
    delim: u8,
    geom: Option<GeomSpec>,
    /// Le quote WKB configurate, non i default del contratto: il dataset
    /// sopravvive alle opzioni, e senza portarsele dietro la lettura tornerebbe
    /// al default proprio dopo che l'inferenza ha rispettato il flag.
    wkb_limits: WkbLimits,
    attrs: Vec<(usize, ColType)>,
    layers: Vec<LayerContract>,
    /// Il rifiuto dell'unico layer: geometria dichiarata senza CRS.
    rifiuto: Option<PlenoraIoError>,
    proposte: Proposte,
}

impl OpenDatasetHandle for CsvDataset {
    fn layer_state(&self, layer: LayerId) -> plenora_io_core::driver::LayerReadState<'_> {
        plenora_io_core::driver::LayerReadState::single(
            &self.layers,
            layer,
            plenora_io_core::driver::LayerReadState {
                refusal: self.rifiuto.as_ref(),
                proposals: Some(&self.proposte),
                estimated_rows: None,
            },
        )
    }

    fn layers(&self) -> &[LayerContract] {
        &self.layers
    }
    fn fidelity_assessment(&self) -> plenora_io_core::FidelityAssessment {
        DESCRIPTOR.fidelity_assessment()
    }
    fn native_read_loss(&self, _index: usize) -> LossReport {
        self.loss.clone()
    }
    fn read_descriptor(&self) -> Option<&plenora_io_core::FormatDescriptor> {
        Some(&DESCRIPTOR)
    }
    fn open_verified_reader(
        &self,
        request: &ReadRequest,
        verified: &plenora_io_core::driver::VerifiedLayer,
    ) -> Result<Box<dyn LayerReader>> {
        let (indices, layer) = verified.projection();
        let include_geometry = self.geom.is_some() && indices.binary_search(&0).is_ok();
        let attrs = indices
            .iter()
            .filter_map(|&index| {
                index
                    .checked_sub(usize::from(self.geom.is_some()))
                    .and_then(|attr_index| self.attrs.get(attr_index))
                    .copied()
            })
            .collect();
        let batch_sizer = request.batch_sizer(layer.contract.schema.as_ref());
        let reader = spawn_parser(
            SorgenteCsv {
                path: self.path.clone(),
                delim: self.delim,
                cella_wkt: self.wkb_limits,
            },
            self.geom.filter(|_| include_geometry),
            attrs,
            layer.contract.schema.clone(),
            batch_sizer,
            layer,
            request.scope.row_limit(),
        )?;
        Ok(reader)
    }
}

/// Classe di una cella per l'inferenza, prima della promozione condivisa.
fn classify(cell: &str) -> ObservedValueClass {
    let t = cell;
    if t.is_empty() {
        return ObservedValueClass::Text;
    }
    if let Ok(value) = t.parse::<i64>() {
        if value.to_string() == t {
            return classify_i64(value);
        }
        return ObservedValueClass::Text;
    }
    // Un intero sintattico fuori da i64 resta testo: passare prima da f64
    // ne altererebbe le cifre meno significative.
    if t.parse::<i128>().is_ok() || t.parse::<u128>().is_ok() {
        return ObservedValueClass::Text;
    }
    if t.parse::<f64>()
        .is_ok_and(|value| value.is_finite() && value.to_string() == t)
    {
        return ObservedValueClass::Number;
    }
    if t == "true" || t == "false" {
        return ObservedValueClass::Boolean;
    }
    ObservedValueClass::Text
}

/// Le quote che le due passate di inferenza consultano.
///
/// Un config privato tipizzato e non i `PipelineLimits` interi: sono le sole
/// due che servono, e passarli tutti darebbe all'inferenza accesso a quote che
/// non le competono — la memoria, per esempio, che governa il batch e non il
/// parsing di una cella.
type QuoteInferenza = plenora_io_core::parser_limits::GeometryRows;

/// Errore di una passata di inferenza che supera il tetto di righe.
fn oltre_le_righe(_righe: usize) -> PlenoraIoError {
    plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
}

/// Le tre inferenze separate di prima, per le prove che le esercitano una
/// alla volta: oggi sono la stessa passata.
#[cfg(test)]
fn infer_types(
    path: &SourceData,
    delim: u8,
    headers: &[String],
    geom_cols: &HashSet<usize>,
    quote: QuoteInferenza,
) -> Result<Vec<(usize, ColType)>> {
    inferisci(path, delim, headers, None, geom_cols, quote, &|| Ok(())).map(|i| i.attrs)
}

#[cfg(test)]
fn infer_wkt_geometry(
    path: &SourceData,
    delim: u8,
    wkt_index: usize,
    quote: QuoteInferenza,
) -> Result<(CoordinateDimensions, Vec<GeometryType>)> {
    let headers: Vec<String> = (0..=wkt_index).map(|i| format!("c{i}")).collect();
    let geom_cols = HashSet::from([wkt_index]);
    inferisci(
        path,
        delim,
        &headers,
        Some(GeomSpec::Wkt(wkt_index)),
        &geom_cols,
        quote,
        &|| Ok(()),
    )
    .map(|i| {
        i.geometria
            // Motivo fallback: Senza colonna WKT dichiarata non c'e' geometria inferita: dimensioni ignote e nessun tipo.
            .unwrap_or((CoordinateDimensions::Unknown, Vec::new()))
    })
}

/// Cio' che la passata unica di inferenza produce dai record.
struct Inferenza {
    /// Tipi degli attributi (RAM O(ncol)).
    attrs: Vec<(usize, ColType)>,
    /// Dimensioni e tipi della colonna WKT, se dichiarata.
    geometria: Option<(CoordinateDimensions, Vec<GeometryType>)>,
    /// Il resoconto nativo con le osservazioni sulle coordinate XY.
    loss: LossReport,
}

/// Una sola passata sui record: struttura (UTF-8, quoting, larghezza, NUL),
/// tipi degli attributi, geometria WKT e osservazioni XY insieme (fino alla
/// 11.2.0 erano una passata strutturale e tre di inferenza sullo stesso file).
///
/// La precedenza degli errori e' quella delle tre passate: un errore degli
/// attributi (riga non leggibile, colonna assente, quota) esce subito, come
/// usciva dalla prima passata; il primo errore della colonna WKT si conserva
/// e si riferisce solo alla fine, se gli attributi non ne hanno dato uno,
/// come quando la seconda passata partiva dopo la prima. Oltre `row_limit`
/// le osservazioni XY continuano su tutti i record, come faceva la terza
/// passata, che il limite non fermava.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)] // Una passata, tre inferenze che condividono i record.
fn inferisci(
    path: &SourceData,
    delim: u8,
    headers: &[String],
    geom: Option<GeomSpec>,
    geom_cols: &HashSet<usize>,
    quote: QuoteInferenza,
    attivo: &dyn Fn() -> Result<()>,
) -> Result<Inferenza> {
    let attr_idx: Vec<usize> = (0..headers.len())
        .filter(|i| !geom_cols.contains(i))
        .collect();
    let mut accs = InferredColumns::seeded(attr_idx.iter().map(|&i| (i, ObservedValueClass::Null)));
    let mut loss = native_read_loss(headers, geom);
    let wkt_index = match geom {
        Some(GeomSpec::Wkt(wi)) => Some(wi),
        _ => None,
    };
    let xy: Option<[usize; 2]> = match geom {
        Some(GeomSpec::Xy(x, y)) => Some([x, y]),
        _ => None,
    };
    let mut dimensions = BTreeSet::new();
    let mut geometry_types = BTreeSet::new();
    let mut errore_wkt: Option<PlenoraIoError> = None;
    let mut rdr = csv_reader(path, delim)?;
    let mut rec = csv::StringRecord::new();
    let mut visitate = 0_usize;
    let osserva_xy = |loss: &mut LossReport, rec: &csv::StringRecord| {
        if let Some(indici) = xy {
            for index in indici {
                if let Some(text) = rec.get(index) {
                    driver_common::observations::coordinate_precision(
                        loss,
                        NativeDriver::Csv,
                        text,
                        0,
                        index as u64,
                    );
                }
            }
        }
    };
    while quote
        .row_limit
        .is_none_or(|limit| (visitate as u64) < limit)
        && rdr.read_record(&mut rec).map_err(wire::read_error)?
    {
        // Prima di osservare le celle: un CSV ostile con miliardi di record
        // rende la passata di inferenza illimitata nel tempo anche se ogni
        // cella e' minuscola, e nessun contatore di riga e' ancora entrato in
        // gioco perche' il reader non ha iniziato.
        visitate = visitate.saturating_add(1);
        if visitate > quote.righe {
            return Err(oltre_le_righe(quote.righe));
        }
        senza_nul(&rec)?;
        for (j, &ci) in attr_idx.iter().enumerate() {
            let cell = required_cell(&rec, ci)?;
            accs[j].observe(if rdr.quoted[ci] {
                ObservedValueClass::Text
            } else if cell.is_empty() {
                ObservedValueClass::Null
            } else {
                classify(cell)
            });
        }
        if let (Some(wi), None) = (wkt_index, &errore_wkt) {
            // Il tetto e' quello **configurato** dal chiamante, non il default
            // del contratto: chi stringe `--max-wkb-cell-bytes` deve vedere il
            // rifiuto anche qui, dove l'AST wkt verrebbe allocato. La fase la
            // dichiara questo sito (`Read`: siamo dentro `open`), non il
            // parser, che e' un analizzatore puro.
            match required_cell(&rec, wi) {
                Err(errore) => errore_wkt = Some(errore),
                Ok(text) if text.is_empty() && !rdr.quoted[wi] => {}
                Ok(text) => match parse_wkt_bounded(text, &quote.cella_wkt) {
                    Ok(geometry) => {
                        dimensions.insert(geometry.dimensions);
                        geometry_types.insert(geometry.geometry_type());
                    }
                    Err(errore) => {
                        errore_wkt = Some(errore.during(plenora_io_model::ErrorPhase::Read));
                    }
                },
            }
        }
        osserva_xy(&mut loss, &rec);
    }
    if xy.is_some() && quote.row_limit.is_some() {
        // Oltre il limite di righe restano le sole osservazioni XY.
        while rdr.read_record(&mut rec).map_err(wire::read_error)? {
            attivo()?;
            senza_nul(&rec)?;
            osserva_xy(&mut loss, &rec);
        }
    }
    if let Some(errore) = errore_wkt {
        return Err(errore);
    }
    let geometria = wkt_index.map(|_| {
        let dimensions = if dimensions.len() == 1 {
            dimensions
                .iter()
                .next()
                .copied()
                // Motivo fallback: In assenza di una dimensione univoca conserva lo stato sconosciuto.
                .unwrap_or(CoordinateDimensions::Unknown)
        } else {
            CoordinateDimensions::Unknown
        };
        (dimensions, geometry_types.into_iter().collect())
    });
    Ok(Inferenza {
        attrs: accs.into_columns(),
        geometria,
        loss,
    })
}

/// La sorgente e le quote che il parser consulta, in un solo argomento.
///
/// Raggrupparle non e' cosmetica: sono tre valori che viaggiano sempre
/// insieme e che nessun chiamante deve poter accoppiare male — un delimitatore
/// di un file con il tetto di un altro sarebbe un difetto silenzioso.
struct SorgenteCsv {
    path: SourceData,
    delim: u8,
    cella_wkt: WkbLimits,
}

fn spawn_parser(
    sorgente: SorgenteCsv,
    geom: Option<GeomSpec>,
    attrs: Vec<(usize, ColType)>,
    schema: SchemaRef,
    mut batch_sizer: plenora_io_core::AdaptiveBatchSizer,
    layer: LayerContract,
    row_limit: Option<u64>,
) -> Result<Box<dyn LayerReader>> {
    let SorgenteCsv {
        path,
        delim,
        cella_wkt,
    } = sorgente;
    spawn_batch_reader(DESCRIPTOR.id(), layer, 2, move |emitter: BatchEmitter| {
        let mut rdr = csv_reader(&path, delim)?;
        let mut rec = csv::StringRecord::new();
        let mut geom_b = geom.map(|_| BinaryBuilder::new());
        let mut wkb_buf: Vec<u8> = Vec::new(); // riusato per riga: 0 alloc WKB nel loop
        let mut builders: Vec<InferredColumnBuilder> = attrs
            .iter()
            .map(|(_, column_type)| InferredColumnBuilder::new(*column_type))
            .collect();
        let mut n = 0usize;
        // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
        let mut remaining = row_limit.unwrap_or(u64::MAX);
        while remaining > 0 {
            remaining -= 1;
            let more = rdr.read_record(&mut rec).map_err(|_| {
                err(&PublicMessage::Curated(
                    "riga CSV non valida: richiesti testo UTF-8 e quoting CSV valido",
                ))
            })?;
            if !more {
                break;
            }
            if let (Some(builder), Some(spec)) = (&mut geom_b, geom) {
                // La fase si dichiara **qui**, non nel parser. `parse_wkt_bounded`
                // e' un analizzatore puro: non sa se sta servendo l'inferenza,
                // questo loop o un writer che ricodifica in uscita, e la fase di
                // default del suo costruttore (`Validate`) e' percio' un
                // segnaposto, non una determinazione.
                //
                // Chi sa e' questo punto: qui `read_record` e' gia' riuscito, e
                // la riga accanto lo dice -- `required_cell` dichiara `Read`.
                // Lasciare `Validate` faceva dire alla busta «non ho cominciato»
                // mentre migliaia di righe erano state lette, contro ERR-003.
                let geometric_columns = match spec {
                    GeomSpec::Wkt(i) => vec![i],
                    GeomSpec::Xy(x, y) => vec![x, y],
                };
                for i in geometric_columns {
                    let cell = required_cell(&rec, i)?;
                    if cell.trim().is_empty() && (!cell.is_empty() || rdr.quoted[i]) {
                        return Err(err(&PublicMessage::Curated(
                            "geometria CSV vuota presente non valida",
                        )));
                    }
                }
                append_geometry(builder, spec, &rec, &mut wkb_buf, cella_wkt)
                    .map_err(|errore| errore.during(plenora_io_model::ErrorPhase::Read))?;
            }
            for (k, (ci, _)) in attrs.iter().enumerate() {
                let cell = required_cell(&rec, *ci)?;
                if cell.is_empty() && !rdr.quoted[*ci] {
                    builders[k].append_null();
                } else if attrs[k].1 == ColType::Text {
                    builders[k].append_str(cell)?;
                } else {
                    let exact = match attrs[k].1 {
                        ColType::Integer => {
                            cell.parse::<i64>().is_ok_and(|v| v.to_string() == cell)
                        }
                        ColType::Number => cell
                            .parse::<f64>()
                            .is_ok_and(|v| v.is_finite() && v.to_string() == cell),
                        ColType::Boolean => cell == "true" || cell == "false",
                        ColType::Text => true,
                    };
                    if rdr.quoted[*ci] || !exact {
                        return Err(err(&PublicMessage::Curated(
                            "cella CSV incompatibile con l'inferenza esatta",
                        )));
                    }
                    builders[k].append_csv_cell(cell)?;
                }
            }
            n += 1;
            if n >= batch_sizer.rows() {
                let batch = finish_batch(&schema, &mut geom_b, &mut builders, n)?;
                batch_sizer.observe(&batch);
                if !emitter.send(batch) {
                    return Ok(());
                }
                n = 0;
            }
        }
        if n > 0 {
            let batch = finish_batch(&schema, &mut geom_b, &mut builders, n)?;
            if !emitter.send(batch) {
                return Ok(());
            }
        }
        Ok(())
    })
}

fn append_geometry(
    geom_b: &mut BinaryBuilder,
    geom: GeomSpec,
    rec: &csv::StringRecord,
    buf: &mut Vec<u8>,
    cella_wkt: WkbLimits,
) -> Result<()> {
    match geom {
        GeomSpec::Wkt(wi) => {
            let cell = required_cell(rec, wi)?.trim();
            if cell.is_empty() {
                geom_b.append_null();
            } else {
                // Stessa quota dell'inferenza, non il default: un flag che
                // vale in una passata e non nell'altra sarebbe peggio che non
                // averlo, perche' il rifiuto arriverebbe a meta' lettura.
                let geometry = parse_wkt_bounded(cell, &cella_wkt)?;
                buf.clear();
                encode_wkb_into_bounded(&geometry, WkbFlavor::Iso, buf, cella_wkt.max_cell_bytes)?;
                geom_b.append_value(buf.as_slice());
            }
        }
        GeomSpec::Xy(xi, yi) => {
            let x_text = required_cell(rec, xi)?.trim();
            let y_text = required_cell(rec, yi)?.trim();
            if x_text.is_empty() && y_text.is_empty() {
                geom_b.append_null();
                return Ok(());
            }
            if x_text.is_empty() || y_text.is_empty() {
                return Err(err(&PublicMessage::Curated(
                    "coordinate CSV incomplete: X e Y devono essere entrambe presenti",
                )));
            }
            let x = x_text
                .parse::<f64>()
                .map_err(|_| err(&PublicMessage::Curated("coordinata X CSV non valida")))?;
            let y = y_text
                .parse::<f64>()
                .map_err(|_| err(&PublicMessage::Curated("coordinata Y CSV non valida")))?;
            if !x.is_finite() || !y.is_finite() {
                return Err(err(&PublicMessage::Curated("coordinate CSV non finite")));
            }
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
            buf.clear();
            encode_wkb_into_bounded(&geometry, WkbFlavor::Iso, buf, cella_wkt.max_cell_bytes)?;
            geom_b.append_value(buf.as_slice());
        }
    }
    Ok(())
}

fn required_cell(record: &csv::StringRecord, index: usize) -> Result<&str> {
    record.get(index).ok_or_else(|| {
        err(&PublicMessage::CuratedWith(
            "riga CSV senza la colonna dichiarata nell'intestazione, indice",
            NumeroStrutturale::Indice(driver_common::saturating_u64(index)),
        ))
    })
}

fn finish_batch(
    schema: &SchemaRef,
    geom_b: &mut Option<BinaryBuilder>,
    builders: &mut [InferredColumnBuilder],
    row_count: usize,
) -> Result<RecordBatch> {
    driver_common::finish_geometry_batch(
        err,
        schema,
        geom_b,
        &mut builders.iter_mut().map(InferredColumnBuilder::finish),
        row_count,
    )
}

// --- scrittura streaming ---------------------------------------------------

struct CsvWriter {
    metadata_check: plenora_io_core::property_plan::NativeMetadataCheck,
    loss: LossReport,
    staging: StagedFile,
    writer: Option<wire::Writer<File>>,
    xy: bool,
    header_written: bool,
    wkb_limits: WkbLimits,
}

impl FormatWriter for CsvWriter {
    fn write(&mut self, batch: &RecordBatch) -> Result<()> {
        let cells = ValidatedArray::columns(batch.columns())?;
        let schema = batch.schema();
        // La geometria e' **facoltativa**: `DataContract::geometry` lo e', e un
        // CSV di soli attributi e' un CSV. Pretenderla rendeva inconvertibile
        // una tabella -- quelle che stanno accanto alle feature class in un
        // FileGDB, per esempio -- verso il formato che di tutti e' il piu'
        // adatto a riceverla. Il descrittore lo diceva gia': `csv` dichiara
        // `CrsWriteSupport::None`, cioe' che un CRS non lo porta, e un CRS si
        // porta su una geometria.
        let geom_idx = geometry_index(&schema);
        let geom_col = match geom_idx {
            Some(indice) => Some(
                batch
                    .column(indice)
                    .as_any()
                    .downcast_ref::<BinaryArray>()
                    .ok_or_else(|| err(&PublicMessage::Curated("colonna geometria non binaria")))?,
            ),
            None => None,
        };
        let limits = self.wkb_limits;
        let w = self
            .writer
            .as_mut()
            .ok_or_else(|| err(&PublicMessage::Curated("writer chiuso")))?;

        if !self.header_written {
            let mut header: Vec<&str> = Vec::new();
            for (i, f) in schema.fields().iter().enumerate() {
                if Some(i) != geom_idx {
                    header.push(f.name());
                }
            }
            // Le colonne della geometria si aggiungono solo se una geometria
            // c'e': un'intestazione con `geometry` sopra una colonna sempre
            // vuota direbbe che il dato e' andato perso, invece che assente.
            if geom_idx.is_some() {
                if self.xy {
                    header.push("x");
                    header.push("y");
                } else {
                    header.push("geometry");
                }
            }
            w.write_record(&header).map_err(|_| {
                err(&PublicMessage::Curated(
                    "scrittura dell'intestazione CSV fallita",
                ))
            })?;
            self.header_written = true;
        }

        // Scrittura per-campo DIRETTA (niente Vec<String> né serde_json::Value
        // per cella): `fbuf` è riusato per formattare numeri/bool.
        let mut fbuf = String::new();
        for row in 0..batch.num_rows() {
            for (i, _) in schema.fields().iter().enumerate() {
                if Some(i) != geom_idx {
                    write_cell(w, &cells[i], row, &mut fbuf)?;
                }
            }
            if let Some(geom_col) = geom_col {
                if geom_col.is_null(row) {
                    w.write_field("").map_err(|_| {
                        err(&PublicMessage::Curated("scrittura di un campo CSV fallita"))
                    })?;
                    if self.xy {
                        w.write_field("").map_err(|_| {
                            err(&PublicMessage::Curated("scrittura di un campo CSV fallita"))
                        })?;
                    }
                } else {
                    // `decode_wkb` e `format_wkt` sono analizzatori condivisi: il loro
                    // costruttore fissa `Validate` perche' non sanno in quale passata
                    // girano. Qui lo stadio e' noto, e ERR-003 chiede la fase in corso.
                    let geom = decode_wkb(geom_col.value(row), &limits)
                        .map_err(|errore| errore.during(plenora_io_model::ErrorPhase::Write))?;
                    if self.xy {
                        match geom.value {
                            WkbValue::Point(point)
                                if geom.dimensions == CoordinateDimensions::Xy =>
                            {
                                fbuf.clear();
                                let _ = write!(fbuf, "{}", point.x);
                                w.write_field(&fbuf).map_err(|_| {
                                    err(&PublicMessage::Curated(
                                        "scrittura di un campo CSV fallita",
                                    ))
                                })?;
                                fbuf.clear();
                                let _ = write!(fbuf, "{}", point.y);
                                w.write_field(&fbuf).map_err(|_| {
                                    err(&PublicMessage::Curated(
                                        "scrittura di un campo CSV fallita",
                                    ))
                                })?;
                            }
                            _ => {
                                return Err(err(&PublicMessage::Curated(
                                    "encoding xy richiede geometrie Point strettamente XY",
                                )))
                            }
                        }
                    } else {
                        fbuf.clear();
                        format_wkt_into(&geom, &mut fbuf)
                            .map_err(|errore| errore.during(plenora_io_model::ErrorPhase::Write))?;
                        w.write_field(&fbuf).map_err(|_| {
                            err(&PublicMessage::Curated("scrittura di un campo CSV fallita"))
                        })?;
                    }
                }
            }
            // Termina il record (dopo i write_field).
            w.write_record(None::<&[u8]>)
                .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))?;
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<Published> {
        let mut w = self
            .writer
            .take()
            .ok_or_else(|| err(&PublicMessage::Curated("writer già chiuso")))?;
        w.flush()
            .map_err(|_| err(&PublicMessage::Curated("flush del CSV fallito")))?;
        drop(w);
        self.loss.merge(&self.metadata_check.compare(
            &CsvDriver,
            plenora_io_core::loss_table::NativeDriver::Csv,
            self.staging.path()?,
        )?);
        let (bytes, outcome) = self.staging.publish()?;
        Ok(Published {
            bytes,
            loss: self.loss,
            fidelity: plenora_io_core::FidelityAssessment::lossless(),
            outcome,
        })
    }
}

/// Scrive una cella attributo DIRETTAMENTE nel writer CSV, senza passare per
/// `serde_json::Value`: stringhe dritte (0 alloc), numeri/bool formattati nel
/// buffer riusato `fbuf`. I tipi non comuni ricadono sul convertitore generico.
fn write_cell<W: std::io::Write>(
    w: &mut wire::Writer<W>,
    col: &ValidatedArray,
    row: usize,
    fbuf: &mut String,
) -> Result<()> {
    let scalar = col.scalar(row)?;
    if matches!(scalar, driver_common::scalar::Scalar::Null) {
        return w
            .write_field("")
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")));
    }
    if let driver_common::scalar::Scalar::Text(value) = scalar {
        w.write_text(value)
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))
    } else if let driver_common::scalar::Scalar::Signed(value) = scalar {
        fbuf.clear();
        let _ = write!(fbuf, "{value}");
        w.write_field(&*fbuf)
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))
    } else if let (driver_common::scalar::Scalar::Float(value), arrow_schema::DataType::Float64) =
        (scalar, col.data_type())
    {
        if !value.is_finite() {
            return Err(err(&PublicMessage::Curated(
                "float CSV non finito non rappresentabile",
            )));
        }
        fbuf.clear();
        let _ = write!(fbuf, "{value}");
        w.write_field(&*fbuf)
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))
    } else if let driver_common::scalar::Scalar::Boolean(value) = scalar {
        w.write_field(if value { "true" } else { "false" })
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))
    } else {
        // Tipo non comune (Date, ecc.): fallback via il convertitore generico.
        let value = col.json(row)?;
        if let JsonValue::String(text) = &value {
            return w
                .write_text(text)
                .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")));
        }
        w.write_field(cell_string(&value))
            .map_err(|_| err(&PublicMessage::Curated("scrittura di un campo CSV fallita")))
    }
}

fn cell_string(v: &JsonValue) -> String {
    match v {
        JsonValue::Null => String::new(),
        JsonValue::String(s) => s.clone(),
        JsonValue::Bool(b) => b.to_string(),
        JsonValue::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn apri_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(test)]
    {
        tests::APERTURE.lock().unwrap().push(path.to_owned());
    }
    std::fs::File::open(path)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
use arrow_array::ArrayRef;

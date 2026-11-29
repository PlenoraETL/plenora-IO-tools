//! `ReadRequest` (projection + pruning, mai filtering — `ENGINEERING.md § Projection e pruning`) e `WritePlan`
//! (`ENGINEERING.md § Interfaccia dei driver`).

use std::sync::Arc;

use arrow_array::{Array, RecordBatch};
use arrow_schema::{DataType, Schema};
use plenora_io_model::contract::{
    DataContract, FieldId, GeometryColumnContract, LayerContract, LayerId,
};
use plenora_io_model::geometry::is_geometry_field;
use plenora_io_model::CancellationToken;
use plenora_io_model::{NumeroStrutturale, PublicMessage};
use plenora_io_model::{PlenoraIoError, Result};

use crate::descriptor::{FormatDescriptor, ProjectionSupport};

#[derive(Clone, Copy, Debug)]
pub struct Bbox {
    pub minx: f64,
    pub miny: f64,
    pub maxx: f64,
    pub maxy: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PruningComparison {
    GreaterThan,
    GreaterThanOrEqual,
    LessThan,
    LessThanOrEqual,
    Equal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PruningScalar {
    Int64(i64),
    Float64(f64),
}

/// Suggerimento di pruning interpretato dal driver **solo** se ha una capacità
/// nativa equivalente, per esempio min/max di row group.
///
/// Non è un filtro: over-return ammesso, under-return vietato. Vedi
/// `ENGINEERING.md § Projection e pruning`.
#[derive(Clone, Debug)]
pub enum PruningPredicate {
    NumericComparison {
        field: FieldId,
        comparison: PruningComparison,
        value: PruningScalar,
    },
    /// Compatibilità v1. Le espressioni non riconosciute vengono ignorate.
    Opaque(String),
}

/// Modalità di projection (`ENGINEERING.md § Projection e pruning`).
///
/// `Required` = il reader produce esattamente la projection o fallisce
/// all'apertura; `BestEffort` = può restituire colonne extra, lo schema
/// effettivo del reader resta autoritativo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectionMode {
    Required,
    BestEffort,
}

/// Estensione della conoscenza richiesta al reader comune.
///
/// `Complete` valida l'operazione fino a EOF ed e' obbligatorio per pipeline
/// operation-atomic come `convert`. `AcceptedRows` consente a un consumatore di
/// summary di arrestarsi dopo il primo batch che porta almeno alla soglia; il
/// batch non viene affettato, quindi resta valido l'overshoot storico. Una
/// diagnostica prodotta prima dello stop e' necessariamente non completa.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReadScope {
    #[default]
    Complete,
    AcceptedRows(u64),
}

impl ReadScope {
    #[must_use]
    pub const fn row_limit(self) -> Option<u64> {
        match self {
            Self::Complete => None,
            Self::AcceptedRows(n) => Some(n),
        }
    }
    #[must_use]
    pub fn remaining_rows(self) -> usize {
        self.row_limit()
            // Motivo fallback: Satura alla capacita della piattaforma quando il limite non e rappresentabile.
            .map_or(usize::MAX, |n| usize::try_from(n).unwrap_or(usize::MAX))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BatchTarget {
    pub target_bytes: usize,
    pub max_rows: usize,
}

impl Default for BatchTarget {
    fn default() -> Self {
        Self {
            target_bytes: 8 * 1024 * 1024,
            max_rows: 65_536,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct AdaptiveBatchSizer {
    target: BatchTarget,
    rows: usize,
}

impl AdaptiveBatchSizer {
    #[must_use]
    pub fn new(schema: &Schema, target: BatchTarget) -> Self {
        Self {
            target,
            rows: effective_batch_rows(schema, target),
        }
    }

    #[must_use]
    pub const fn rows(&self) -> usize {
        self.rows
    }

    /// Aggiorna la stima da un batch gia validato.
    ///
    /// # Preconditions
    /// Il chiamante deve aver applicato `crate::driver::validate_external_batch`.
    /// La firma resta infallibile per compatibilita; vedi il registro
    /// `assurance/registries/limiti-arrow-c.json` (helper Rust).
    pub fn observe(&mut self, batch: &RecordBatch) {
        self.rows = observed_batch_rows(
            batch.num_rows(),
            incremental_batch_memory_size(batch),
            self.target,
        );
    }
}

/// Memoria attribuibile al batch corrente: metadata Arrow posseduti e porzione
/// logica dei buffer necessaria alla slice.
///
/// Evita di riaddebitare l'intera capacity di un parent condiviso, ma continua
/// a contare integralmente un batch non affettato e quindi realmente grande.
///
/// # Preconditions
/// Il batch deve essere gia validato con `crate::driver::validate_external_batch`.
/// La firma resta infallibile fino alla prossima major; vedi il registro
/// `assurance/registries/limiti-arrow-c.json` (helper Rust).
#[must_use]
pub fn incremental_batch_memory_size(batch: &RecordBatch) -> usize {
    batch.columns().iter().fold(0usize, |total, array| {
        let data = array.to_data();
        let metadata = data
            .get_array_memory_size()
            .saturating_sub(data.get_buffer_memory_size());
        let attributed = data.get_slice_memory_size().map_or_else(
            |_| data.get_array_memory_size(),
            |slice| metadata.saturating_add(slice),
        );
        total.saturating_add(attributed)
    })
}

pub struct ReadRequest {
    pub layer: LayerId,
    /// La geometria è inclusa solo se richiesta dalla projection, necessaria per
    /// `spatial_pruning_hint`, o richiesta dal contratto del consumatore — mai
    /// forzata per letture puramente tabellari (`ENGINEERING.md § Projection e pruning`).
    pub projected_fields: Option<Vec<FieldId>>,
    pub projection_mode: ProjectionMode,
    pub pruning_predicate: Option<PruningPredicate>,
    pub spatial_pruning_hint: Option<Bbox>,
    pub scope: ReadScope,
    pub batch_target: BatchTarget,
    pub cancellation: CancellationToken,
}

/// Applica la semantica fail-closed di `ProjectionMode::Required`.
///
/// # Errors
///
/// Restituisce [`PlenoraIoError::projection_unsupported`] se la richiesta
/// esige una projection esatta che il descrittore non dichiara come tale.
pub fn validate_read_projection(
    descriptor: &FormatDescriptor,
    request: &ReadRequest,
) -> Result<()> {
    if request.projection_mode == ProjectionMode::Required
        && request.projected_fields.is_some()
        && descriptor.projection_support() != ProjectionSupport::Exact
    {
        return Err(PlenoraIoError::projection_unsupported(descriptor.id()));
    }
    Ok(())
}

/// Risolve una projection esatta e costruisce il contratto effettivo.
///
/// Gli indici restituiti sono deduplicati e ordinati secondo lo schema nativo.
/// In `BestEffort` gli ID fuori range vengono ignorati; in `Required` causano
/// un errore all'apertura del reader.
///
/// # Errors
///
/// Restituisce [`PlenoraIoError::Contract`] quando la modalità è `Required` e
/// un field id richiesto è fuori dallo schema nativo.
pub fn project_layer_contract(
    source: &LayerContract,
    request: &ReadRequest,
) -> Result<(Vec<usize>, LayerContract)> {
    plenora_io_model::primary::validate_contract(&source.contract)?;
    project_verified_contract(source, request)
}

pub(crate) fn project_verified_contract(
    source: &LayerContract,
    request: &ReadRequest,
) -> Result<(Vec<usize>, LayerContract)> {
    let mut indices = match &request.projected_fields {
        None => (0..source.contract.schema.fields().len()).collect::<Vec<_>>(),
        Some(field_ids) => {
            let mut indices = Vec::with_capacity(field_ids.len());
            for field_id in field_ids {
                let index = field_id.0 as usize;
                if index >= source.contract.schema.fields().len() {
                    if request.projection_mode == ProjectionMode::Required {
                        return Err(PlenoraIoError::contratto_redatto(
                            &PublicMessage::CuratedWith(
                                "projection Required: field id fuori range,",
                                NumeroStrutturale::Indice(u64::from(field_id.0)),
                            ),
                        ));
                    }
                    continue;
                }
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
            indices
        }
    };
    indices.sort_unstable();

    let fields = indices
        .iter()
        .map(|&index| source.contract.schema.field(index).as_ref().clone())
        .collect::<Vec<_>>();
    let schema = Arc::new(Schema::new_with_metadata(
        fields,
        source.contract.schema.metadata().clone(),
    ));
    let geometry = source.contract.geometry.clone().and_then(|geometry| {
        indices
            .iter()
            .position(|&index| index == geometry.field_id.0 as usize)
            // `index` e' la posizione nella projection, limitata dal numero di
            // campi dello schema: ordini di grandezza sotto 2^32. Un cast
            // controllato introdurrebbe un ramo d'errore irraggiungibile.
            .map(|index| GeometryColumnContract {
                #[allow(clippy::cast_possible_truncation)]
                field_id: FieldId(index as u32),
                ..geometry
            })
    });
    let mut layer = source.clone();
    let schema =
        plenora_io_model::primary::emit(&schema, geometry.as_ref().map(|g| g.field_id.0 as usize))?;
    layer.contract = DataContract { schema, geometry };
    Ok((indices, layer))
}

/// Traduce il target in byte in un numero di righe conservativo per i reader
/// che costruiscono batch incrementali.
///
/// È una stima (`ENGINEERING.md § Projection e pruning`), non un limite di memoria: le colonne variabili e la
/// geometria possono avere righe atipiche.
#[must_use]
pub fn effective_batch_rows(schema: &Schema, target: BatchTarget) -> usize {
    let estimated_row_bytes = schema
        .fields()
        .iter()
        .map(|field| {
            if is_geometry_field(field) {
                512
            } else {
                estimated_type_bytes(field.data_type())
            }
        })
        .sum::<usize>()
        .max(1);
    let byte_rows = target.target_bytes.max(1) / estimated_row_bytes;
    target.max_rows.max(1).min(byte_rows.max(1))
}

fn observed_batch_rows(row_count: usize, batch_bytes: usize, target: BatchTarget) -> usize {
    if row_count == 0 || batch_bytes == 0 {
        return target.max_rows.max(1);
    }
    let rows_for_bytes =
        (target.target_bytes.max(1).saturating_mul(row_count) / batch_bytes).max(1);
    rows_for_bytes.min(target.max_rows.max(1))
}

// Tabella di stima: i tipi testuali restano una riga esplicita anche se il
// valore coincide con il fallback, per rendere leggibile la stima per tipo.
#[allow(clippy::match_same_arms)]
fn estimated_type_bytes(data_type: &DataType) -> usize {
    match data_type {
        DataType::Boolean | DataType::Int8 | DataType::UInt8 => 1,
        DataType::Int16 | DataType::UInt16 | DataType::Float16 => 2,
        DataType::Int32
        | DataType::UInt32
        | DataType::Float32
        | DataType::Date32
        | DataType::Time32(_) => 4,
        DataType::Int64
        | DataType::UInt64
        | DataType::Float64
        | DataType::Date64
        | DataType::Time64(_)
        | DataType::Timestamp(_, _)
        | DataType::Duration(_) => 8,
        DataType::Decimal128(_, _) => 16,
        DataType::Decimal256(_, _) => 32,
        // `.max(1)` garantisce un valore >= 1: la perdita di segno e'
        // impossibile e la stima resta quella storica.
        #[allow(clippy::cast_sign_loss)]
        DataType::FixedSizeBinary(size) => (*size).max(1) as usize,
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => 64,
        DataType::Binary | DataType::LargeBinary | DataType::BinaryView => 128,
        _ => 64,
    }
}

/// Piano di scrittura di un dataset: 1..N layer pubblicati insieme (D11).
///
/// L'ordine è canonico; i nomi devono essere unici (validato dal driver).
pub struct WritePlan {
    pub layers: Vec<WriteLayer>,
}

pub struct WriteLayer {
    pub name: String,
    pub contract: DataContract,
}

impl ReadRequest {
    #[must_use]
    pub fn batch_sizer(&self, schema: &Schema) -> AdaptiveBatchSizer {
        AdaptiveBatchSizer::new(schema, self.batch_target)
    }
}

#[cfg(test)]
mod tests;

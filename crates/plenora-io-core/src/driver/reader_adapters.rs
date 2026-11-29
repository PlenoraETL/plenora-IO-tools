//! Adattatori comuni applicati ai `LayerReader`.

use plenora_io_model::diagnostics::DiagnosticCause;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use arrow_array::{Array, BinaryArray, LargeBinaryArray, RecordBatch};
use plenora_io_model::budget::{
    ConcurrencyLease, CountedLease, InternalMemoryLease, OperationBudget, OperationCounter,
};
use plenora_io_model::contract::{
    CoordinateDimensions, GeometryEncoding, GeometryType, LayerContract, LayerId,
};
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::wkb::inspect_wkb;
use plenora_io_model::{
    CancellationToken, ErrorCategory, ErrorPhase, PlenoraIoError, RemoteEffect, Result,
    RetryDisposition, RowDiagnosticColumn, RowDiagnosticExample, RowDiagnosticScope,
    RowDiagnostics, RowDiagnosticsCompleteness, ROW_DIAGNOSTICS_CONTRACT,
    ROW_DIAGNOSTICS_INDEX_BASIS, ROW_DIAGNOSTIC_COLUMN_UNATTESTABLE,
};
use plenora_io_model::{IoErrorCode, NumeroStrutturale, PublicMessage};

use crate::loss::{declare_crs_inconsistency, LossReport};
use crate::request::{effective_batch_rows, incremental_batch_memory_size, BatchTarget, ReadScope};

use super::{limite_o_scadenza, saturating_usize, LayerReader, OpenDatasetHandle};
use crate::driver::spool::StagedSpool;

/// Guardia preventiva prima dei parser strutturali: la stessa quota cumulativa
/// viene addebitata alla scoperta delle entry, senza leggere fuori budget.
pub(super) fn verify_source(path: &std::path::Path, opts: &crate::ReadOptions) -> Result<()> {
    let path = crate::SourceData::from(path.to_path_buf());
    opts.ensure_active()?;
    // Motivo fallback: Lunghezza ignota: la verifica preventiva non rifiuta; il lettore limita i byte effettivi.
    if path.length().unwrap_or(0) > opts.max_input_bytes() {
        return Err(
            plenora_io_model::quota::Quota::InputBytes.exceeded(plenora_io_model::ErrorPhase::Read)
        );
    }
    Ok(())
}

/// Vincoli nativi descritti dall'ingresso e applicati dalla verifica comune.
#[derive(Default)]
pub struct ReadConstraints<'a> {
    pub unsupported_fields: &'a [usize],
    pub native_geometry_count: Option<usize>,
}
impl ReadConstraints<'_> {
    /// Verifica i vincoli sullo scope di colonne richiesto.
    /// # Errors
    /// Geometrie native non rappresentabili o colonne geometriche non dichiarate.
    pub fn verify(&self, fields: Option<&[plenora_io_model::contract::FieldId]>) -> Result<()> {
        use plenora_io_model::error_table::Situation;
        if self.native_geometry_count.is_some_and(|count| count > 1) {
            return Err(Situation::MultipleNativeGeometryFields.error());
        }
        if fields.map_or(!self.unsupported_fields.is_empty(), |fields| {
            fields
                .iter()
                .any(|field| self.unsupported_fields.contains(&(field.0 as usize)))
        }) {
            return Err(Situation::UndeclaredGeometryField.error());
        }
        Ok(())
    }
}

/// Contratto e indici prodotti dalla verifica comune, prima di aprire il decoder.
pub struct VerifiedLayer {
    index: usize,
    indices: Vec<usize>,
    layer: LayerContract,
}
impl VerifiedLayer {
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }
    #[must_use]
    pub fn projection(&self) -> (Vec<usize>, LayerContract) {
        (self.indices.clone(), self.layer.clone())
    }
}

pub(super) fn prepare_layer_index<D: OpenDatasetHandle + ?Sized>(
    dataset: &D,
    descriptor: Option<&crate::FormatDescriptor>,
    request: &crate::ReadRequest,
    projection_first: bool,
) -> Result<usize> {
    let index = dataset
        .layers()
        .iter()
        .position(|l| l.id == request.layer)
        .ok_or_else(|| plenora_io_model::error_table::Situation::MissingLayer.error())?;
    if projection_first {
        if let Some(descriptor) = descriptor {
            crate::validate_read_projection(descriptor, request)?;
        }
    }
    if let Some(error) = dataset.rifiuto_del_layer(request.layer) {
        return Err(error);
    }
    if !projection_first {
        if let Some(descriptor) = descriptor {
            crate::validate_read_projection(descriptor, request)?;
        }
    }
    Ok(index)
}

/// Risolve layer e proiezione prima di aprire il decoder.
/// # Errors
/// Layer mancante o rifiutato, selezione incoerente o proiezione non supportata.
pub fn verify_layer<D: OpenDatasetHandle + ?Sized>(
    dataset: &D,
    request: &crate::ReadRequest,
) -> Result<VerifiedLayer> {
    select_layer(dataset, Some(request.layer))?;
    let descriptor = dataset.read_descriptor();
    let index = prepare_layer_index(dataset, descriptor, request, false)?;
    dataset
        .read_constraints(index)
        .verify(request.projected_fields.as_deref())?;
    let source = &dataset.layers()[index];
    let (indices, layer) = if let Some(descriptor) = descriptor {
        if descriptor.projection_support() == crate::ProjectionSupport::Exact {
            crate::request::project_verified_contract(source, request).map_err(|error| {
                // GeoParquet ha storicamente classificato l'indice fuori range come unsupported.
                if descriptor.id() == "geoparquet" && error.code == IoErrorCode::Contract {
                    let mut error = error;
                    error.category = ErrorCategory::Unsupported;
                    error.code = IoErrorCode::Unsupported;
                    error.situazione = None;
                    error
                } else {
                    error
                }
            })?
        } else {
            (
                (0..source.contract.schema.fields().len()).collect(),
                source.clone(),
            )
        }
    } else {
        (
            (0..source.contract.schema.fields().len()).collect(),
            source.clone(),
        )
    };
    Ok(VerifiedLayer {
        index,
        indices,
        layer,
    })
}

/// Selezione comune per API, inspect, read e convert.
/// # Errors
/// Selezione esplicita in conflitto o dataset che richiede un indice.
pub fn select_layer<D: OpenDatasetHandle + ?Sized>(
    dataset: &D,
    requested: Option<LayerId>,
) -> Result<LayerId> {
    use plenora_io_model::error_table::Situation;
    let explicit = dataset.explicit_layer();
    if let Some(id) = requested {
        if explicit.is_some_and(|selected| selected != id) {
            return Err(Situation::InvalidConfiguration.error_with(&PublicMessage::Curated(
                "selezione oggetto in fase validate: opzione di formato e layer indicano oggetti diversi")));
        }
        return Ok(id);
    }
    if let Some(id) = explicit.or_else(|| dataset.default_layer()) {
        return Ok(id);
    }
    if let [layer] = dataset.layers() {
        return Ok(layer.id);
    }
    Err(
        Situation::BindingLayerSelectionRequiredPrepare.error_with(&PublicMessage::Curated(
            "scegliere --layer: selezione automatica richiede un solo oggetto totale e leggibile",
        )),
    )
}

/// Collega budget, quote condivise e verifica del CRS assunto ai reader del dataset, propagando
/// errori strutturali e di budget.
///
/// Gli oggetti rifiutati restano enumerabili da layers e inspect,
/// mentre il loro reader restituisce il rifiuto.
///
/// # Errors
///
/// Errori strutturali del contenitore e del budget dell'operazione.
pub fn with_read_budget(
    dataset: Box<dyn OpenDatasetHandle>,
    opts: &crate::driver::ReadOptions,
    physical_row_indices_attestable: bool,
) -> Result<Box<dyn OpenDatasetHandle>> {
    DatasetVerificato::with_read_budget(dataset, opts, physical_row_indices_attestable)
        .map(|dataset| Box::new(dataset) as Box<dyn OpenDatasetHandle>)
}

impl DatasetVerificato {
    fn with_read_budget(
        dataset: Box<dyn OpenDatasetHandle>,
        opts: &crate::driver::ReadOptions,
        physical_row_indices_attestable: bool,
    ) -> Result<Self> {
        if let Some(assunto) = opts.assume_crs.as_deref() {
            plenora_io_model::crs::valida_crs_assunto(assunto)?;
        }
        let mut rifiuti = BTreeMap::new();
        for layer in dataset.layers() {
            if dataset.rifiuto_del_layer(layer.id).is_some() {
                continue;
            }
            if let Err(error) = plenora_io_model::primary::validate_contract(&layer.contract) {
                rifiuti.insert(layer.id.0, error);
                continue;
            }
            let geometrie = match layer.contract.geometries() {
                Ok(geometrie) => geometrie,
                Err(errore) => {
                    rifiuti.insert(layer.id.0, errore);
                    continue;
                }
            };
            if geometrie.is_empty() && opts.assume_crs.is_some() {
                rifiuti.insert(
                    layer.id.0,
                    plenora_io_model::error_table::Situation::IneffectiveCrsAssumption.error(),
                );
                continue;
            }
            for geometria in &geometrie {
                // Il contratto nomina la colonna geometrica, e chi la cerca nei
                // batch -- la validazione, il conteggio dei componenti, gli esempi
                // di perdita, chi consuma l'Arrow -- la cerca per nome. Un nome
                // che lo schema ripete fa trovare la prima occorrenza, che puo'
                // non essere la geometria: un campo validato al posto di un altro,
                // in silenzio. Il nome ambiguo si rifiuta qui, per ogni driver.
                let omonimi = layer
                    .contract
                    .schema
                    .fields()
                    .iter()
                    .filter(|campo| campo.name() == &geometria.name)
                    .count();
                if omonimi > 1 {
                    rifiuti.insert(layer.id.0, PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                    "colonna geometrica ambigua: il suo nome compare piu' volte nello schema del \
                     layer",
                )));
                    break;
                }
                // GEO-005 e GEO-020 sul CRS emesso, per ogni driver: nessuno emette
                // una definizione o un identificatore che la scrittura IPC rifiuterebbe.
                let verifica = plenora_io_model::crs::verifica_crs_assunto(
                    opts.assume_crs.as_deref(),
                    &geometria.crs,
                )
                .and_then(|()| plenora_io_model::crs::verifica_crs_emesso(&geometria.crs));
                if let Err(errore) = verifica {
                    rifiuti.insert(layer.id.0, errore);
                }
            }
        }
        // Un formato che non conserva gli oggetti illeggibili trasforma in errore
        // d'apertura i rifiuti che **questi controlli comuni** hanno deciso. Un
        // rifiuto che il driver stesso dichiara (`rifiuto_del_layer`) e' invece
        // sempre uno stato enumerato: il driver ha gia' scelto di descrivere il
        // layer e di non leggerlo -- lo Shapefile senza `.prj`, il DBF che non si
        // decodifica, il CSV con geometria e senza CRS (L-IO3) -- e `io.inspect`
        // lo pubblica con le proposte. Fino alla 10.0.0 anche quel rifiuto
        // chiudeva l'apertura, e il driver non aveva modo di dire «c'e', ma».
        if !dataset.preserves_unreadable_objects() {
            for layer in dataset.layers() {
                if let Some(error) = rifiuti.remove(&layer.id.0) {
                    return Err(error);
                }
            }
        }
        Ok(Self {
            vista: opts.vista.clone(),
            dataset,
            budget: opts.budget().clone(),
            physical_row_indices_attestable,
            rifiuti,
        })
    }
}

struct DatasetVerificato {
    dataset: Box<dyn OpenDatasetHandle>,
    vista: Option<Arc<crate::archivio::Vista>>,
    budget: OperationBudget,
    physical_row_indices_attestable: bool,
    /// I layer il cui CRS non passa le verifiche comuni, per id di layer.
    rifiuti: BTreeMap<u32, PlenoraIoError>,
}

impl OpenDatasetHandle for DatasetVerificato {
    fn read_constraints(&self, index: usize) -> ReadConstraints<'_> {
        self.dataset.read_constraints(index)
    }
    fn read_descriptor(&self) -> Option<&crate::FormatDescriptor> {
        self.dataset.read_descriptor()
    }
    fn preserves_unreadable_objects(&self) -> bool {
        self.dataset.preserves_unreadable_objects()
    }
    fn layers(&self) -> &[LayerContract] {
        self.dataset.layers()
    }

    fn explicit_layer(&self) -> Option<LayerId> {
        self.dataset.explicit_layer()
    }

    fn default_layer(&self) -> Option<LayerId> {
        self.dataset.default_layer()
    }

    fn fidelity_assessment(&self) -> crate::loss::FidelityAssessment {
        self.dataset.fidelity_assessment()
    }

    fn rifiuto_del_layer(&self, layer: LayerId) -> Option<PlenoraIoError> {
        self.rifiuti
            .get(&layer.0)
            .cloned()
            .or_else(|| self.dataset.rifiuto_del_layer(layer))
    }

    fn proposte(&self, layer: LayerId) -> plenora_io_model::proposte::Proposte {
        self.dataset.proposte(layer)
    }

    fn righe_stimate(&self, layer: LayerId) -> Option<plenora_io_model::proposte::RigheStimate> {
        (!self.rifiuti.contains_key(&layer.0))
            .then(|| self.dataset.righe_stimate(layer))
            .flatten()
    }

    fn open_layer_reader(
        &self,
        request: &crate::request::ReadRequest,
    ) -> Result<Box<dyn LayerReader>> {
        let verified = verify_layer(self, request)?;
        self.budget.context().ensure_active()?;
        // Il lease precede intenzionalmente la creazione del reader: diversi
        // driver avviano qui il worker parser e non devono farlo fuori quota.
        let operation_lease = self.budget.context().lease_concurrency()?;
        let columns = reserve_columns(&self.budget, &verified.layer)?;
        let reader = self.dataset.open_verified_reader(request, &verified)?;
        commit_columns(columns)?;
        let native_loss = self.dataset.native_read_loss(verified.index);
        let physical_row_indices_attestable = self.physical_row_indices_attestable
            && request.pruning_predicate.is_none()
            && request.spatial_pruning_hint.is_none();
        let mut reader = VerifiedReader::verified(
            reader,
            self.budget.clone(),
            physical_row_indices_attestable,
            request.cancellation.clone(),
            request.batch_target,
            request.scope,
            operation_lease,
        );
        reader.vista.clone_from(&self.vista);
        reader.native_loss = native_loss;
        Ok(Box::new(reader))
    }
}

/// Consegna operation-atomic: il primo `next_batch` drena e verifica tutto lo scope nello
/// `StagedSpool`, senza esporre prefissi prima di un errore.
///
/// I batch passano dalla RAM al file IPC
/// oltre soglia, con lease vive e picco soglia più batch corrente; la consegna Streaming resta non
/// implementata.
#[derive(Clone, Copy)]
enum Delivery {
    Atomic,
    Direct,
    Sliced(usize),
    Diagnostic,
}

struct VerifiedReader {
    inner: Option<Box<dyn LayerReader>>,
    contract: LayerContract,
    loss: LossReport,
    native_loss: LossReport,
    delivery: Delivery,
    pending: Option<(RecordBatch, usize)>,
    forwarded_total: Option<u64>,
    vista: Option<Arc<crate::archivio::Vista>>,
    budget: Option<OperationBudget>,
    rows_scanned: u64,
    physical_row_indices_attestable: bool,
    /// Costruito al primo batch, con lo schema effettivo di lettura: prima
    /// di allora non c'e' uno schema da dichiarare allo spool.
    spool: Option<StagedSpool>,
    drained: bool,
    terminal_error: Option<PlenoraIoError>,
    cancellation: CancellationToken,
    batch_target: BatchTarget,
    scope: ReadScope,
    operation_lease: Option<ConcurrencyLease>,
}

fn reserve_columns(
    budget: &OperationBudget,
    contract: &LayerContract,
) -> Result<Option<CountedLease>> {
    let columns = u64::try_from(contract.contract.schema.fields().len())
        .map_err(|_| plenora_io_model::quota::Quota::Columns.exceeded(ErrorPhase::Read))?;
    if columns == 0 {
        Ok(None)
    } else {
        budget
            .try_lease(OperationCounter::Columns, columns)
            .map(Some)
    }
}

fn commit_columns(columns: Option<CountedLease>) -> Result<()> {
    if let Some(lease) = columns {
        let amount = lease.amount();
        lease.commit(amount)?;
    }
    Ok(())
}

impl VerifiedReader {
    #[cfg(test)]
    fn new(
        inner: Box<dyn LayerReader>,
        budget: OperationBudget,
        physical_row_indices_attestable: bool,
        cancellation: CancellationToken,
        batch_target: BatchTarget,
        scope: ReadScope,
        operation_lease: ConcurrencyLease,
    ) -> Result<Self> {
        commit_columns(reserve_columns(&budget, inner.contract())?)?;
        Ok(Self::verified(
            inner,
            budget,
            physical_row_indices_attestable,
            cancellation,
            batch_target,
            scope,
            operation_lease,
        ))
    }

    fn verified(
        inner: Box<dyn LayerReader>,
        budget: OperationBudget,
        physical_row_indices_attestable: bool,
        cancellation: CancellationToken,
        batch_target: BatchTarget,
        scope: ReadScope,
        operation_lease: ConcurrencyLease,
    ) -> Self {
        let mut reader = Self::direct(inner, cancellation, Delivery::Atomic);
        reader.budget = Some(budget);
        reader.physical_row_indices_attestable = physical_row_indices_attestable;
        reader.batch_target = batch_target;
        reader.scope = scope;
        reader.operation_lease = Some(operation_lease);
        reader
    }

    fn direct(
        inner: Box<dyn LayerReader>,
        cancellation: CancellationToken,
        delivery: Delivery,
    ) -> Self {
        Self {
            contract: inner.contract().clone(),
            loss: reader_loss(inner.as_ref()),
            inner: Some(inner),
            native_loss: LossReport::default(),
            delivery,
            pending: None,
            forwarded_total: None,
            vista: None,
            budget: None,
            rows_scanned: 0,
            physical_row_indices_attestable: false,
            spool: None,
            drained: false,
            terminal_error: None,
            cancellation,
            batch_target: BatchTarget::default(),
            scope: ReadScope::Complete,
            operation_lease: None,
        }
    }

    fn pull_batch(&mut self) -> Result<Option<RecordBatch>> {
        super::check_cancelled(&self.cancellation, ErrorPhase::Read)?;
        let Some(inner) = self.inner.as_mut() else {
            return Ok(None);
        };
        let result = super::next_external_batch(inner.as_mut());
        self.loss = reader_loss(inner.as_ref());
        self.forwarded_total = inner.accepted_total();
        if !matches!(result, Ok(Some(_))) {
            self.inner = None;
            if matches!(self.delivery, Delivery::Direct) {
                self.forwarded_total = None;
            }
        }
        result
    }

    fn next_output(&mut self) -> Result<Option<RecordBatch>> {
        if matches!(self.delivery, Delivery::Atomic) && !self.drained {
            self.drained = true;
            let result = self.drain_operation();
            // Anche uno scope limitato rilascia il decoder quando e' stato verificato.
            self.inner = None;
            result?;
        }
        loop {
            if let Some((batch, offset)) = self.pending.take() {
                let rows = match self.delivery {
                    Delivery::Sliced(rows) => rows,
                    Delivery::Atomic => effective_batch_rows(
                        self.contract.contract.schema.as_ref(),
                        self.batch_target,
                    ),
                    _ => batch.num_rows(),
                };
                let take = (batch.num_rows() - offset).min(rows);
                let output = batch.slice(offset, take);
                if offset + take < batch.num_rows() {
                    self.pending = Some((batch, offset + take));
                }
                return Ok(Some(output));
            }
            let next = if matches!(self.delivery, Delivery::Atomic) {
                self.spool
                    .as_mut()
                    .map_or(Ok(None), StagedSpool::next_batch)
            } else {
                self.pull_batch()
            };
            let Some(batch) = next? else {
                return Ok(None);
            };
            if matches!(self.delivery, Delivery::Atomic | Delivery::Sliced(_)) {
                self.pending = Some((batch, 0));
            } else {
                return Ok(Some(batch));
            }
        }
    }

    // Ciclo di drenaggio con contabilizzazione, diagnostica e stati terminali
    // in sequenza: la lunghezza e' negli stati da coprire, non in complessita'
    // logica.
    #[allow(clippy::too_many_lines)]
    fn drain_operation(&mut self) -> Result<()> {
        let budget = self.budget.clone().ok_or_else(|| {
            PlenoraIoError::contratto_redatto(&PublicMessage::Curated(
                "reader atomico senza budget",
            ))
        })?;
        if self.scope == ReadScope::AcceptedRows(0) {
            return Ok(());
        }
        let mut violations = ReadViolationAccumulator::new(
            self.physical_row_indices_attestable,
            READ_DIAGNOSTIC_EXAMPLES_LIMIT,
        );
        loop {
            budget.context().ensure_active().map_err(|error| {
                terminal_scan_error(
                    limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            // **Due target distinti, non uno.** La memoria deve coprire anche
            // l'ingombro strutturale del batch in coda allo spool, perche' e'
            // quello che la lease dovra' contabilizzare dopo la riduzione;
            // l'output no, perche' `PER_BATCH_OVERHEAD_BYTES` e' occupazione
            // interna della libreria e non byte prodotti. Sommarlo anche li'
            // avrebbe consumato quota di uscita che nessuno scrive.
            //
            // Senza l'addendo sulla memoria la prenotazione poteva risultare
            // **piu' piccola** dell'ingombro contabilizzato — bastava un
            // `max_wkb_cell_bytes` inferiore all'overhead — e allo spool
            // sarebbe arrivata una lease sottodimensionata: `shrink_to`
            // riduce, non allarga, e il ramo che la chiama scatta solo nel
            // verso opposto.
            // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
            let target_batch = u64::try_from(self.batch_target.target_bytes).unwrap_or(u64::MAX);
            let batch_bytes_output = target_batch.saturating_add(cell_bytes_u64(budget.context()));
            let batch_bytes_memoria =
                batch_bytes_output.saturating_add(crate::driver::spool::PER_BATCH_OVERHEAD_BYTES);
            // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
            let batch_rows = u64::try_from(self.batch_target.max_rows).unwrap_or(u64::MAX);
            let available_memory = bounded(
                budget.context().effective_remaining_memory(),
                batch_bytes_memoria,
            );
            let available_rows = bounded(budget.remaining(OperationCounter::Rows), batch_rows);
            let available_output = bounded(output_disponibile(&budget), batch_bytes_output);
            if available_memory == 0 {
                // Senza memoria non si puo' materializzare nulla, nemmeno per
                // scoprire la fine della sorgente: una sonda qui leggerebbe
                // fuori quota, che e' esattamente cio' che il budget vieta.
                return Err(terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        plenora_io_model::quota::Quota::MemoryBytes
                            .exceeded(plenora_io_model::ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                ));
            }
            if available_rows == 0 || available_output == 0 {
                // Righe o output esauriti possono essere semplicemente la fine
                // della sorgente: un dataset di N righe letto con quota N deve
                // riuscire. La sonda pero' avviene **dentro** quota — la lease
                // di memoria bounda cio' che il driver puo' materializzare
                // mentre scopriamo se ha finito.
                let probe = budget
                    .context()
                    .lease_memory_internal(available_memory)
                    .map_err(|error| {
                        terminal_scan_error(
                            error,
                            &violations,
                            self.physical_row_indices_attestable,
                        )
                    })?;
                let next = self.pull_batch().map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
                drop(probe);
                if next.is_some() {
                    return Err(terminal_scan_error(
                        limite_o_scadenza(
                            budget.context(),
                            (if available_rows == 0 {
                                plenora_io_model::quota::Quota::Rows
                            } else {
                                budget.output_quota()
                            })
                            .exceeded(ErrorPhase::Read),
                            ErrorPhase::Read,
                        ),
                        &violations,
                        self.physical_row_indices_attestable,
                    ));
                }
                break;
            }
            // Ogni operazione prenota al massimo il target bounded del proprio
            // batch, non tutto il residuo condiviso. L'inutilizzato torna
            // subito al budget.
            // Il tipo e' annotato perche' qui inizia la proprieta' della
            // memoria del batch: da questa riga fino allo spool c'e' un solo
            // titolare, e il nome lo rende leggibile senza risalire al
            // context.
            let mut memory_lease: InternalMemoryLease = budget
                .context()
                .lease_memory_internal(available_memory)
                .map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            let rows_lease = budget
                .try_lease(OperationCounter::Rows, available_rows)
                .map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            let output_lease = budget
                .try_lease(OperationCounter::OutputBytes, available_output)
                .map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            let next = self.pull_batch();
            let Some(batch) = next.map_err(|error| {
                terminal_scan_error(
                    limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?
            else {
                drop(memory_lease);
                drop(rows_lease);
                break;
            };
            let rows = u64::try_from(batch.num_rows()).map_err(|_| {
                terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        plenora_io_model::quota::Quota::Rows
                            .exceeded(plenora_io_model::ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            let bytes = u64::try_from(incremental_batch_memory_size(&batch)).map_err(|_| {
                terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        plenora_io_model::quota::Quota::MemoryBytes
                            .exceeded(plenora_io_model::ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            if rows > rows_lease.amount()
                || bytes > memory_lease.bytes()
                || bytes > output_lease.amount()
            {
                return Err(terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        (if rows > rows_lease.amount() {
                            plenora_io_model::quota::Quota::Rows
                        } else if bytes > memory_lease.bytes() {
                            plenora_io_model::quota::Quota::MemoryBytes
                        } else {
                            budget.output_quota()
                        })
                        .exceeded(ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                ));
            }
            let batch_violations = collect_read_violations(
                &self.contract,
                &batch,
                self.rows_scanned,
                &budget.context().limits().wkb_limits(),
            )
            .map_err(|error| {
                terminal_scan_error(
                    limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            let batch = with_effective_read_schema(&self.contract, batch).map_err(|error| {
                terminal_scan_error(
                    limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            violations.record_all(batch_violations).map_err(|error| {
                terminal_scan_error(
                    limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            let geometry_components = if violations.is_empty() {
                geometry_components(&self.contract, &batch, &budget).map_err(|error| {
                    terminal_scan_error(error, &violations, self.physical_row_indices_attestable)
                })?
            } else {
                0
            };
            let geometry_lease = (geometry_components > 0)
                .then(|| {
                    budget.try_lease(OperationCounter::GeometryComponents, geometry_components)
                })
                .transpose()
                .map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            if rows > 0 {
                rows_lease.commit(rows).map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            } else {
                drop(rows_lease);
            }
            // L0.3: la memoria **non** si committa. `commit` la consumerebbe
            // per sempre, e i batch bufferizzati la accumulerebbero fino a
            // O(dataset). La lease di materializzazione resta viva finche' il
            // batch non e' entrato nello spool, che prende la propria lease di
            // residenza: da quel momento la memoria e' contabilizzata dove il
            // batch vive davvero, e torna quando lo lascia.
            //
            // `OutputBytes` invece resta cumulativo: e' quota consumata, non
            // occupazione trattenuta.
            if bytes > 0 {
                output_lease.commit(bytes).map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            } else {
                drop(output_lease);
            }
            if let Some(lease) = geometry_lease {
                lease.commit(geometry_components).map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            }
            self.rows_scanned = self.rows_scanned.checked_add(rows).ok_or_else(|| {
                terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        plenora_io_model::quota::Quota::Rows
                            .exceeded(plenora_io_model::ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                )
            })?;
            // **Handoff senza finestra.** La prenotazione di
            // materializzazione era larga per necessita' — target del batch
            // piu' tetto per cella, perche' prima di leggere non si sa quanto
            // occupera'. Ora la grandezza e' nota: `shrink_to` porta la
            // prenotazione a quella, restituendo **solo** l'eccedenza, e la
            // lease ridotta si sposta per `move` nello spool.
            //
            // Rilasciare e riacquistare — che e' cio' che questo punto faceva
            // fino a S4.c — lasciava un istante in cui il batch e' in RAM e
            // non lo conta nessuno. Con un budget condiviso, cioe' `convert`,
            // un'altra operazione poteva infilarcisi e prenotare memoria che
            // di fatto non c'era.
            //
            // La grandezza include `PER_BATCH_OVERHEAD_BYTES`: un batch
            // custodito occupa sempre almeno l'ingombro della propria presenza
            // in coda, anche senza righe ne' colonne, ed e' lo stesso valore
            // che lo spool usa per decidere la migrazione.
            let accounted = bytes.saturating_add(crate::driver::spool::PER_BATCH_OVERHEAD_BYTES);
            // Fail-closed prima della cessione. `shrink_to` riduce e basta:
            // se l'ingombro contabilizzato eccedesse la prenotazione, lo
            // spool custodirebbe un batch con una lease che non lo copre, e
            // la contabilita' direbbe meno di quanto la libreria occupa
            // davvero. Meglio fallire qui, dove la causa e' visibile.
            if accounted > memory_lease.bytes() {
                return Err(terminal_scan_error(
                    limite_o_scadenza(
                        budget.context(),
                        plenora_io_model::quota::Quota::MemoryBytes
                            .exceeded(plenora_io_model::ErrorPhase::Read),
                        ErrorPhase::Read,
                    ),
                    &violations,
                    self.physical_row_indices_attestable,
                ));
            }
            if accounted < memory_lease.bytes() {
                memory_lease.shrink_to(accounted).map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            }
            if violations.is_empty() {
                let spool = match self.spool.as_mut() {
                    Some(spool) => spool,
                    None => self.spool.insert(StagedSpool::new(
                        batch.schema(),
                        budget.clone(),
                        self.cancellation.clone(),
                    )),
                };
                spool.push(batch, memory_lease).map_err(|error| {
                    terminal_scan_error(
                        limite_o_scadenza(budget.context(), error, ErrorPhase::Read),
                        &violations,
                        self.physical_row_indices_attestable,
                    )
                })?;
            } else {
                // Non è più possibile esporre alcun prefisso accepted. Si
                // continua il drain soltanto per completare i conteggi, e lo
                // spool rilascia subito quota di memoria e batch.
                if let Some(spool) = self.spool.as_mut() {
                    spool.clear();
                }
            }
            if matches!(self.scope, ReadScope::AcceptedRows(limit) if self.rows_scanned >= limit) {
                return if violations.is_empty() {
                    self.seal_spool()
                } else {
                    Err(violations.into_error(false, Some("read_scope_row_limit_reached")))
                };
            }
        }
        if violations.is_empty() {
            self.seal_spool()
        } else {
            Err(violations.into_error(true, None))
        }
    }

    /// Sigilla lo spool: da qui in poi si legge soltanto. Separare le due fasi
    /// e' cio' che rende l'atomicita' operativa verificabile invece che
    /// sperata — nessun batch puo' entrare dopo che il primo e' uscito.
    fn seal_spool(&mut self) -> Result<()> {
        self.spool.as_mut().map_or(Ok(()), StagedSpool::seal)
    }
}

const READ_DIAGNOSTIC_EXAMPLES_LIMIT: u64 = 64;

/// Prenotazione bounded: mai piu' del residuo, mai meno di uno.
///
/// Il minimo a uno serve a distinguere "quota finita" da "target nullo": con
/// zero non si potrebbe nemmeno sondare la fine della sorgente.
const fn bounded(residuo: u64, batch_cap: u64) -> u64 {
    let cap = if batch_cap == 0 { 1 } else { batch_cap };
    if residuo < cap {
        residuo
    } else {
        cap
    }
}

/// Quota di output prelevabile sotto il contatore cumulativo e il tetto derivato
/// `output_expansion_ratio`. Compone entrambi prima di chiedere una lease.
fn output_disponibile(budget: &OperationBudget) -> u64 {
    let capacita = budget.context().limits().max_output_bytes();
    let residuo = budget.remaining(OperationCounter::OutputBytes);
    let consumato = capacita.saturating_sub(residuo);
    residuo.min(budget.output_limit().saturating_sub(consumato))
}

/// Tetto per cella in `u64`, saturante.
///
/// `PipelineLimits` lo espone in `usize` perche' e' la grandezza di un buffer;
/// qui serve sommarlo a un target in byte.
fn cell_bytes_u64(context: &plenora_io_model::budget::PipelineContext) -> u64 {
    // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
    u64::try_from(context.limits().max_wkb_cell_bytes()).unwrap_or(u64::MAX)
}

#[cfg(test)]
impl VerifiedReader {
    /// Vero se lo spool ha migrato su disco almeno una volta.
    ///
    /// Lo spool e' privato, e a rilettura conclusa il suo stato corrente non
    /// distingue piu' "non ha spillato" da "ha spillato e ha finito". Senza
    /// questo seam, un test che verifica il completamento sotto quota stretta
    /// non potrebbe escludere che la quota fosse in realta' sufficiente.
    fn ha_spillato(&self) -> bool {
        self.spool.as_ref().is_some_and(StagedSpool::spilled_once)
    }
}

impl LayerReader for VerifiedReader {
    fn contract(&self) -> &LayerContract {
        &self.contract
    }
    fn next_batch(&mut self) -> Result<Option<RecordBatch>> {
        if let Some(error) = &self.terminal_error {
            return Err(error.clone());
        }
        let result = super::check_cancelled(&self.cancellation, ErrorPhase::Read)
            .and_then(|()| self.next_output());
        if let Err(error) = &result {
            self.inner = None;
            self.pending = None;
            self.spool = None;
            self.forwarded_total = None;
            self.terminal_error = Some(error.clone());
        }
        result
    }
    fn accepted_total(&self) -> Option<u64> {
        if matches!(self.delivery, Delivery::Atomic) {
            (self.drained && self.terminal_error.is_none()).then_some(self.rows_scanned)
        } else {
            self.inner
                .as_ref()
                .and_then(|inner| inner.accepted_total())
                .or(self.forwarded_total)
        }
    }
    fn loss_report(&self) -> LossReport {
        let mut loss = self
            .inner
            .as_ref()
            .map_or_else(|| self.loss.clone(), |inner| reader_loss(inner.as_ref()));
        loss.merge(&self.native_loss);
        loss
    }
}

#[cfg(test)]
fn validate_read_batch(
    contract: &LayerContract,
    batch: &RecordBatch,
    row_offset: u64,
    physical_row_indices_attestable: bool,
    wkb: &WkbLimits,
) -> Result<()> {
    let violations = collect_read_violations(contract, batch, row_offset, wkb)?;
    if violations.is_empty() {
        Ok(())
    } else {
        Err(read_rejection_error(
            violations,
            physical_row_indices_attestable,
            true,
            None,
        ))
    }
}

// Sequenza lineare di controlli, uno per vincolo del contratto di lettura: la
// lunghezza e' nel numero di vincoli, non in complessita' logica.
#[allow(clippy::too_many_lines)]
/// Raccoglie le violazioni del contratto di lettura su un batch.
///
/// `wkb` sono i limiti **dell'operazione**, non i default del contratto: fino
/// a S5.1 questa funzione usava `WkbLimits::default()` perche' non li
/// riceveva, quindi un `--max-wkb-cell-bytes` piu' stretto era applicato in
/// inferenza e nella materializzazione ma non qui — l'unico punto del percorso
/// comune che ogni driver attraversa.
fn collect_read_violations(
    contract: &LayerContract,
    batch: &RecordBatch,
    row_offset: u64,
    wkb: &WkbLimits,
) -> Result<BTreeMap<u64, (DiagnosticCause, String)>> {
    if !read_schemas_are_compatible(batch.schema().as_ref(), contract.contract.schema.as_ref()) {
        return Err(read_schema_mismatch());
    }
    let mut violations = BTreeMap::<u64, (DiagnosticCause, String)>::new();
    for (column_index, field) in batch.schema().fields().iter().enumerate() {
        if field.is_nullable() {
            continue;
        }
        let array = batch.column(column_index);
        for row in 0..batch.num_rows() {
            if array.is_null(row) {
                let index = physical_index(row_offset, row)?;
                violations.entry(index).or_insert_with(|| {
                    (
                        DiagnosticCause::ContractNullability,
                        field.name().to_owned(),
                    )
                });
            }
        }
    }
    for geometry in &contract.contract.geometries()? {
        let index = usize::try_from(geometry.field_id.0).map_err(|_| {
            PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                "field_id geometrico fuori intervallo",
            ))
        })?;
        // Finding #1 review 2026-08-15: `RecordBatch::column` panica su OOB.
        // Il driver IPC verifica ora `field_id` contro la posizione fisica
        // dello schema all'`open`, ma la barriera runtime qui e' comunque
        // necessaria: batch prodotti da driver che non applicano la stessa
        // verifica, batch materializzati in test, o schemi che divergono da
        // quelli attesi dal contratto non devono terminare il processo.
        let array = batch.columns().get(index).ok_or_else(|| {
            PlenoraIoError::schema_redatto(&PublicMessage::CuratedBetween(
                "field_id geometrico fuori dallo schema: indice",
                NumeroStrutturale::Indice(super::saturating_u64(index)),
                "su campi del batch",
                NumeroStrutturale::Conteggio(super::saturating_u64(batch.num_columns())),
            ))
        })?;
        let limits = *wkb;
        let mut inspect = |row: usize, bytes: Option<&[u8]>| -> Result<()> {
            let source_index = physical_index(row_offset, row)?;
            if violations.contains_key(&source_index) {
                return Ok(());
            }
            let Some(bytes) = bytes else {
                if !geometry.nullable {
                    violations.insert(
                        source_index,
                        (DiagnosticCause::ContractNullability, geometry.name.clone()),
                    );
                }
                return Ok(());
            };
            let inspection = inspect_wkb(bytes, &limits);
            if let Err(ref error) = inspection {
                if error.category == ErrorCategory::ResourceLimit {
                    return Err(error.clone());
                }
            }
            let Ok(inspected) = inspection else {
                violations.insert(
                    source_index,
                    (
                        DiagnosticCause::ConversionInvalidGeometry,
                        geometry.name.clone(),
                    ),
                );
                return Ok(());
            };
            // REJ-002 per un valore: buona forma, poi SRID, poi tipi e dimensioni.
            // Uno SRID su un membro e' malformato (GEO-009); sotto `ewkb` uno
            // SRID esterno diverso da quello del campo, o in un campo che non lo
            // dichiara, contraddice il CRS ed e' della classe `crs`; un valore
            // senza SRID in un campo che lo dichiara ha lo SRID del campo.
            let cause = if !inspected.nested_dimensions_coherent {
                Some(DiagnosticCause::ContractCoordinateDimensions)
            } else if inspected.srid_on_member
                || (geometry.encoding != GeometryEncoding::Ewkb && inspected.contains_srid)
            {
                Some(DiagnosticCause::ContractGeometryEncoding)
            } else if geometry.encoding == GeometryEncoding::Ewkb
                && inspected.srid.is_some()
                && inspected.srid != geometry.srid
            {
                Some(CAUSA_SRID)
            } else if !geometry.geometry_types.is_empty()
                && !geometry.geometry_types.contains(&GeometryType::Unknown)
                && !geometry.geometry_types.contains(&inspected.geometry_type)
            {
                Some(DiagnosticCause::ContractGeometryType)
            } else if geometry.dimensions != CoordinateDimensions::Unknown
                && geometry.dimensions != inspected.dimensions
            {
                Some(DiagnosticCause::ContractCoordinateDimensions)
            } else {
                None
            };
            if let Some(cause) = cause {
                violations.insert(source_index, (cause, geometry.name.clone()));
            }
            Ok(())
        };
        if let Some(values) = array.as_any().downcast_ref::<BinaryArray>() {
            for row in 0..values.len() {
                inspect(
                    row,
                    if values.is_null(row) {
                        None
                    } else {
                        Some(values.value(row))
                    },
                )?;
            }
        } else if let Some(values) = array.as_any().downcast_ref::<LargeBinaryArray>() {
            for row in 0..values.len() {
                inspect(
                    row,
                    if values.is_null(row) {
                        None
                    } else {
                        Some(values.value(row))
                    },
                )?;
            }
        } else {
            return Err(PlenoraIoError::redatto(
                IoErrorCode::Generic,
                ErrorCategory::Schema,
                ErrorPhase::Read,
                RemoteEffect::None,
                RetryDisposition::Never,
                &PublicMessage::Curated("colonna geometrica letta non Binary/LargeBinary"),
            ));
        }
    }
    if violations.is_empty() {
        return Ok(violations);
    }
    Ok(violations)
}

fn read_schemas_are_compatible(
    physical: &arrow_schema::Schema,
    effective: &arrow_schema::Schema,
) -> bool {
    physical.fields().len() == effective.fields().len()
        && physical
            .metadata()
            .iter()
            .all(|(key, value)| effective.metadata().get(key) == Some(value))
        && physical
            .fields()
            .iter()
            .zip(effective.fields())
            .all(|(physical, effective)| {
                physical.name() == effective.name()
                    && physical.data_type() == effective.data_type()
                    && physical.is_nullable() == effective.is_nullable()
                    && physical
                        .metadata()
                        .iter()
                        .all(|(key, value)| effective.metadata().get(key) == Some(value))
            })
}

fn with_effective_read_schema(contract: &LayerContract, batch: RecordBatch) -> Result<RecordBatch> {
    let effective = &contract.contract.schema;
    if batch.schema().as_ref() == effective.as_ref() {
        return Ok(batch);
    }
    if !read_schemas_are_compatible(batch.schema().as_ref(), effective.as_ref()) {
        return Err(read_schema_mismatch());
    }
    let options = arrow_array::RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
    RecordBatch::try_new_with_options(effective.clone(), batch.columns().to_vec(), &options)
        .map_err(|_| read_schema_mismatch())
}

fn read_schema_mismatch() -> PlenoraIoError {
    PlenoraIoError::redatto(
        IoErrorCode::Generic,
        ErrorCategory::Schema,
        ErrorPhase::Read,
        RemoteEffect::None,
        RetryDisposition::Never,
        &PublicMessage::Curated(
            "schema del batch letto diverso dal contratto effettivo dichiarato",
        ),
    )
}

fn physical_index(row_offset: u64, row: usize) -> Result<u64> {
    row_offset
        .checked_add(u64::try_from(row).map_err(|_| {
            plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
        })?)
        .ok_or_else(|| {
            plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
        })
}

#[cfg(test)]
fn read_rejection_error(
    violations: BTreeMap<u64, (DiagnosticCause, String)>,
    physical_row_indices_attestable: bool,
    reached_eof: bool,
    knowledge_limit: Option<&'static str>,
) -> PlenoraIoError {
    let mut accumulator = ReadViolationAccumulator::new(
        physical_row_indices_attestable,
        READ_DIAGNOSTIC_EXAMPLES_LIMIT,
    );
    accumulator
        .record_all(violations)
        .expect("a materialized batch cannot exceed u64 diagnostic counts");
    accumulator.into_error(reached_eof, knowledge_limit)
}

/// Uno SRID di valore che contraddice il CRS del campo (GEO-009, classe `crs`).
const CAUSA_SRID: DiagnosticCause = DiagnosticCause::ContractSrid;

struct ReadViolationAccumulator {
    physical_row_indices_attestable: bool,
    examples_limit: u64,
    observed_total: u64,
    counts: BTreeMap<String, u64>,
    examples: BTreeMap<
        u64,
        (
            DiagnosticCause,
            Option<plenora_io_model::diagnostics::DiagnosticFieldName>,
        ),
    >,
    column_names_attestable: bool,
    /// La causa della prima violazione in ordine di riga: decide la categoria
    /// (REJ-002).
    prima_causa: Option<DiagnosticCause>,
}

impl ReadViolationAccumulator {
    const fn new(physical_row_indices_attestable: bool, examples_limit: u64) -> Self {
        Self {
            physical_row_indices_attestable,
            examples_limit,
            observed_total: 0,
            counts: BTreeMap::new(),
            examples: BTreeMap::new(),
            column_names_attestable: true,
            prima_causa: None,
        }
    }

    const fn is_empty(&self) -> bool {
        self.observed_total == 0
    }

    fn record_all(&mut self, violations: BTreeMap<u64, (DiagnosticCause, String)>) -> Result<()> {
        for (source_index, (cause, column)) in violations {
            self.prima_causa.get_or_insert(cause);
            let column = RowDiagnosticColumn::attest(column);
            self.column_names_attestable &= column.is_attested();
            self.observed_total = self.observed_total.checked_add(1).ok_or_else(|| {
                plenora_io_model::quota::Quota::Rows.exceeded(plenora_io_model::ErrorPhase::Read)
            })?;
            let cause_count = self.counts.entry(cause.as_str().to_owned()).or_default();
            *cause_count = cause_count.checked_add(1).ok_or_else(|| {
                PlenoraIoError::limite_redatto(&PublicMessage::Curated(
                    "overflow nel conteggio delle cause diagnostiche",
                ))
            })?;
            if self.physical_row_indices_attestable
                && self.examples.len() < saturating_usize(self.examples_limit)
            {
                self.examples
                    .entry(source_index)
                    .or_insert_with(|| (cause, column.into_option()));
            }
        }
        Ok(())
    }

    fn diagnostics(
        &self,
        reached_eof: bool,
        knowledge_limit: Option<&'static str>,
    ) -> RowDiagnostics {
        let observed_total = self.observed_total;
        if !self.physical_row_indices_attestable {
            let mut knowledge_limits = vec!["source_row_identity_unattestable".to_owned()];
            if !self.column_names_attestable {
                knowledge_limits.push(ROW_DIAGNOSTIC_COLUMN_UNATTESTABLE.to_owned());
            }
            if !reached_eof {
                knowledge_limits.push(
                    knowledge_limit
                        // Motivo fallback: La lettura interrotta dichiara conoscenza incompleta anche senza motivo specifico.
                        .unwrap_or("scan_terminated_before_eof")
                        .to_owned(),
                );
            }
            return RowDiagnostics {
                contract: ROW_DIAGNOSTICS_CONTRACT.to_owned(),
                scope: RowDiagnosticScope::Read,
                index_basis: ROW_DIAGNOSTICS_INDEX_BASIS.to_owned(),
                completeness: RowDiagnosticsCompleteness::Unknown,
                knowledge_limits: Some(knowledge_limits),
                observed_total,
                total: None,
                input_total: None,
                counts: self.counts.clone(),
                examples_limit: self.examples_limit,
                examples_truncated: false,
                examples: Vec::new(),
                diagnostic_state_counts: None,
                write_outcome: None,
            };
        }
        let examples = self
            .examples
            .iter()
            .map(|(source_index, (cause, column))| RowDiagnosticExample {
                source_index: *source_index,
                cause: *cause,
                column: column.clone(),
                key: None,
                write_state: None,
            })
            .collect::<Vec<_>>();
        RowDiagnostics {
            contract: ROW_DIAGNOSTICS_CONTRACT.to_owned(),
            scope: RowDiagnosticScope::Read,
            index_basis: ROW_DIAGNOSTICS_INDEX_BASIS.to_owned(),
            completeness: if reached_eof && self.column_names_attestable {
                RowDiagnosticsCompleteness::Complete
            } else {
                RowDiagnosticsCompleteness::Partial
            },
            knowledge_limits: (!reached_eof || !self.column_names_attestable).then(|| {
                let mut limits = Vec::new();
                if !reached_eof {
                    limits.push(
                        knowledge_limit
                            // Motivo fallback: La lettura interrotta dichiara conoscenza incompleta anche senza motivo specifico.
                            .unwrap_or("scan_terminated_before_eof")
                            .to_owned(),
                    );
                }
                if !self.column_names_attestable {
                    limits.push(ROW_DIAGNOSTIC_COLUMN_UNATTESTABLE.to_owned());
                }
                limits
            }),
            observed_total,
            total: reached_eof.then_some(observed_total),
            input_total: None,
            counts: self.counts.clone(),
            examples_limit: self.examples_limit,
            examples_truncated: observed_total > examples.len() as u64,
            examples,
            diagnostic_state_counts: None,
            write_outcome: None,
        }
    }

    fn into_error(
        self,
        reached_eof: bool,
        knowledge_limit: Option<&'static str>,
    ) -> PlenoraIoError {
        let observed_total = self.observed_total;
        let diagnostics = self.diagnostics(reached_eof, knowledge_limit);
        let categoria = if self.prima_causa == Some(CAUSA_SRID) {
            ErrorCategory::Crs
        } else {
            ErrorCategory::DataMapping
        };
        let error = PlenoraIoError::redatto(
            IoErrorCode::Generic,
            categoria,
            ErrorPhase::Read,
            RemoteEffect::None,
            RetryDisposition::Never,
            &PublicMessage::CuratedWith(
                "righe lette non conformi al contratto dichiarato:",
                NumeroStrutturale::Conteggio(observed_total),
            ),
        );
        error.with_row_diagnostics(diagnostics)
    }
}

fn terminal_scan_error(
    mut error: PlenoraIoError,
    violations: &ReadViolationAccumulator,
    physical_row_indices_attestable: bool,
) -> PlenoraIoError {
    if violations.is_empty() {
        return error;
    }
    debug_assert_eq!(
        violations.physical_row_indices_attestable,
        physical_row_indices_attestable
    );
    let knowledge_limit = if error.category == ErrorCategory::Cancelled {
        "scan_cancelled_before_eof"
    } else if error.category == ErrorCategory::Timeout {
        "scan_deadline_exceeded_before_eof"
    } else {
        "scan_terminated_before_eof"
    };
    let common = violations.diagnostics(false, Some(knowledge_limit));
    error.row_diagnostics = Some(Box::new(match error.row_diagnostics.take() {
        Some(driver) => {
            // Motivo fallback: Merge non rappresentabile: conserva la diagnosi comune e dichiara il limite di conoscenza.
            merge_interrupted_read_diagnostics(common.clone(), *driver).unwrap_or_else(|| {
                let mut fallback = common;
                let limits = fallback.knowledge_limits.get_or_insert_default();
                if !limits
                    .iter()
                    .any(|value| value == "driver_row_diagnostics_invalid")
                {
                    limits.push("driver_row_diagnostics_invalid".to_owned());
                    limits.sort();
                }
                fallback.completeness = if physical_row_indices_attestable {
                    RowDiagnosticsCompleteness::Partial
                } else {
                    RowDiagnosticsCompleteness::Unknown
                };
                fallback.total = None;
                fallback
            })
        }
        None => common,
    }));
    error
}

fn merge_interrupted_read_diagnostics(
    common: RowDiagnostics,
    driver: RowDiagnostics,
) -> Option<RowDiagnostics> {
    if common.validate().is_err()
        || driver.validate().is_err()
        || common.scope != RowDiagnosticScope::Read
        || driver.scope != RowDiagnosticScope::Read
        || common.contract != driver.contract
        || common.index_basis != driver.index_basis
    {
        return None;
    }
    let observed_total = common.observed_total.checked_add(driver.observed_total)?;
    let mut counts = common.counts;
    for (cause, count) in driver.counts {
        let merged = counts
            .get(&cause)
            .copied()
            // Motivo fallback: Conteggio assente: nessun elemento contribuisce alla somma.
            .unwrap_or(0)
            .checked_add(count)?;
        counts.insert(cause, merged);
    }
    let examples_limit = common
        .examples_limit
        .max(driver.examples_limit)
        .min(READ_DIAGNOSTIC_EXAMPLES_LIMIT);
    let unknown = common.completeness == RowDiagnosticsCompleteness::Unknown
        || driver.completeness == RowDiagnosticsCompleteness::Unknown;
    let mut examples_by_index = BTreeMap::new();
    if !unknown {
        for example in common.examples.into_iter().chain(driver.examples) {
            let has_capacity = examples_by_index.len() < examples_limit as usize;
            match examples_by_index.entry(example.source_index) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    if has_capacity {
                        entry.insert(example);
                    }
                }
                std::collections::btree_map::Entry::Occupied(entry) => {
                    if entry.get() != &example {
                        return None;
                    }
                }
            }
        }
    }
    let examples = examples_by_index.into_values().collect::<Vec<_>>();
    let mut knowledge_limits = BTreeSet::<String>::new();
    for limit in common
        .knowledge_limits
        .into_iter()
        .flatten()
        .chain(driver.knowledge_limits.into_iter().flatten())
    {
        knowledge_limits.insert(limit);
    }
    let diagnostics = RowDiagnostics {
        contract: common.contract,
        scope: RowDiagnosticScope::Read,
        index_basis: common.index_basis,
        completeness: if unknown {
            RowDiagnosticsCompleteness::Unknown
        } else {
            RowDiagnosticsCompleteness::Partial
        },
        knowledge_limits: Some(knowledge_limits.into_iter().collect()),
        observed_total,
        total: None,
        input_total: None,
        counts,
        examples_limit,
        examples_truncated: observed_total > examples.len() as u64
            && examples.len() as u64 == examples_limit,
        examples,
        diagnostic_state_counts: None,
        write_outcome: None,
    };
    diagnostics.validate().ok().map(|()| diagnostics)
}

fn geometry_components(
    contract: &LayerContract,
    batch: &RecordBatch,
    budget: &OperationBudget,
) -> Result<u64> {
    let mut total = 0_u64;
    for geometry in &contract.contract.geometries()? {
        total = total
            .checked_add(column_geometry_components(geometry, batch, budget)?)
            .ok_or_else(|| {
                plenora_io_model::quota::Quota::GeometryComponents
                    .exceeded(plenora_io_model::ErrorPhase::Read)
            })?;
    }
    Ok(total)
}

fn column_geometry_components(
    geometry: &plenora_io_model::contract::GeometryColumnContract,
    batch: &RecordBatch,
    budget: &OperationBudget,
) -> Result<u64> {
    let Some(index) = batch
        .schema()
        .fields()
        .iter()
        .position(|field| field.name() == &geometry.name)
    else {
        // Una projection tabellare può escludere legittimamente la geometria.
        return Ok(0);
    };
    // **Due tetti, entrambi validi.** Il primo e' per singola geometria —
    // `effective_wkb_components()`, gia' composto con `max_vertices` — e il
    // secondo e' il residuo del contatore cumulativo: una geometria non puo'
    // superare ne' il proprio tetto ne' quanto resta all'intera operazione.
    //
    // Fino a S5.1 qui compariva solo il secondo. Con una quota cumulativa
    // ampia — il default e' oltre sedici milioni — il tetto per cella non
    // legava mai, e `--max-wkb-components` non aveva effetto sulla
    // validazione del batch.
    let context_limits = budget.context().limits();
    let limits = WkbLimits {
        max_cell_bytes: context_limits.max_wkb_cell_bytes(),
        max_components: context_limits
            .effective_wkb_components()
            .min(saturating_usize(
                budget.remaining(OperationCounter::GeometryComponents),
            )),
        max_depth: context_limits.max_wkb_depth(),
    };
    let array = batch.column(index);
    let mut total = 0_u64;
    let mut inspect = |bytes: &[u8]| -> Result<()> {
        let components = u64::try_from(
            inspect_wkb(bytes, &limits)
                .map_err(|error| {
                    if error.category == ErrorCategory::ResourceLimit
                        && error.situazione
                            == Some(plenora_io_model::error_table::Situation::QuotaExceeded(
                                plenora_io_model::quota::Quota::WkbComponents,
                            ))
                        && budget.remaining(OperationCounter::GeometryComponents)
                            < u64::try_from(context_limits.effective_wkb_components())
                                // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
                                .unwrap_or(u64::MAX)
                    {
                        plenora_io_model::quota::Quota::GeometryComponents
                            .exceeded(ErrorPhase::Read)
                    } else {
                        context_limits.quota_error(error, ErrorPhase::Read)
                    }
                })?
                .components,
        )
        .map_err(|_| {
            plenora_io_model::quota::Quota::GeometryComponents
                .exceeded(plenora_io_model::ErrorPhase::Read)
        })?;
        total = total.checked_add(components).ok_or_else(|| {
            plenora_io_model::quota::Quota::GeometryComponents
                .exceeded(plenora_io_model::ErrorPhase::Read)
        })?;
        Ok(())
    };
    if let Some(values) = array.as_any().downcast_ref::<BinaryArray>() {
        for row in 0..values.len() {
            if !values.is_null(row) {
                inspect(values.value(row))?;
            }
        }
        return Ok(total);
    }
    if let Some(values) = array.as_any().downcast_ref::<LargeBinaryArray>() {
        for row in 0..values.len() {
            if !values.is_null(row) {
                inspect(values.value(row))?;
            }
        }
        return Ok(total);
    }
    Err(PlenoraIoError::limite_redatto(&PublicMessage::Curated(
        "colonna geometrica non binaria nel reader budgeted",
    )))
}

/// Adatta i batch prodotti da un reader al target comune di `ENGINEERING.md § Projection e pruning`.
///
/// Lo slicing Arrow non copia i buffer e quindi limita la cardinalità esposta,
/// non la memoria già allocata dal reader sottostante.
#[must_use]
pub fn with_batch_target(
    reader: Box<dyn LayerReader>,
    target: BatchTarget,
    cancellation: CancellationToken,
) -> Box<dyn LayerReader> {
    let rows_per_batch = effective_batch_rows(reader.contract().contract.schema.as_ref(), target);
    Box::new(VerifiedReader::direct(
        reader,
        cancellation,
        Delivery::Sliced(rows_per_batch),
    ))
}

/// Facciata di compatibilita' del reader comune per cancellazione e stato terminale.
#[must_use]
pub fn with_cancellation(
    reader: Box<dyn LayerReader>,
    cancellation: CancellationToken,
) -> Box<dyn LayerReader> {
    Box::new(VerifiedReader::direct(
        reader,
        cancellation,
        Delivery::Direct,
    ))
}

pub fn with_native_report(reader: Box<dyn LayerReader>, loss: LossReport) -> Box<dyn LayerReader> {
    let mut reader =
        VerifiedReader::direct(reader, CancellationToken::default(), Delivery::Diagnostic);
    reader.native_loss = loss;
    Box::new(reader)
}

fn reader_loss(reader: &dyn LayerReader) -> LossReport {
    let mut loss = reader.loss_report();
    declare_crs_inconsistency(reader.contract(), &mut loss);
    loss
}

/// Enforcement runtime di `ReaderConcurrency::SingleActiveReader` (`ENGINEERING.md § Interfaccia dei driver`).
/// Il lease è per-handle: viene rilasciato a EOF/errore o al drop anticipato.
#[derive(Clone)]
pub struct SingleReaderGate {
    active: Arc<AtomicBool>,
    driver: &'static str,
}

impl SingleReaderGate {
    #[must_use]
    pub fn new(driver: &'static str) -> Self {
        Self {
            active: Arc::new(AtomicBool::new(false)),
            driver,
        }
    }

    /// Apre l'unico reader ammesso dal gate, prendendone il lease.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::reader_busy`] se un reader è già attivo;
    /// altrimenti propaga l'errore della closure `create`.
    pub fn open<F>(&self, layer: LayerId, create: F) -> Result<Box<dyn LayerReader>>
    where
        F: FnOnce() -> Result<Box<dyn LayerReader>>,
    {
        self.active
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| PlenoraIoError::reader_busy(self.driver, layer.0))?;

        let lease = ReaderLease {
            active: self.active.clone(),
            released: false,
        };
        match create() {
            Ok(inner) => Ok(Box::new(SingleActiveLayerReader { inner, lease })),
            Err(error) => {
                drop(lease);
                Err(error)
            }
        }
    }
}

struct ReaderLease {
    active: Arc<AtomicBool>,
    released: bool,
}

impl ReaderLease {
    fn release(&mut self) {
        if !self.released {
            self.active.store(false, Ordering::Release);
            self.released = true;
        }
    }
}

impl Drop for ReaderLease {
    fn drop(&mut self) {
        self.release();
    }
}

struct SingleActiveLayerReader {
    inner: Box<dyn LayerReader>,
    lease: ReaderLease,
}

impl LayerReader for SingleActiveLayerReader {
    fn contract(&self) -> &LayerContract {
        self.inner.contract()
    }

    fn next_batch(&mut self) -> Result<Option<RecordBatch>> {
        let result = super::next_external_batch(self.inner.as_mut());
        if !matches!(result, Ok(Some(_))) {
            self.lease.release();
        }
        result
    }

    /// Inoltra: la gate sull'unicita' del reader non tocca la cardinalita'.
    fn accepted_total(&self) -> Option<u64> {
        self.inner.accepted_total()
    }

    fn loss_report(&self) -> LossReport {
        self.inner.loss_report()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
type BudgetedDataset = DatasetVerificato;

#[cfg(test)]
type BudgetedReader = VerifiedReader;

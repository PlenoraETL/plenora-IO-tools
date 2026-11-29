//! driver-ipc — Arrow IPC (`.arrow`) ⇄ `RecordBatch`. **Pass-through nativo**:
//! l'IPC È già Arrow, quindi schema (inclusi i metadati `geoarrow.wkb` + `crs`) e
//! buffer passano SENZA conversione — Lossless, zero decode/encode WKB, streaming
//! reale (il `FileReader` è un iteratore pull, nessun thread). È il formato di
//! interscambio canonico fra plenora-IO-tools e plenora-data-tools.
#![forbid(unsafe_code)]

#[cfg(test)]
use plenora_io_model::contract::DataContract;

use plenora_io_core::options::FormatOptions;
use plenora_io_core::{SourceData, SourceReader};

use std::fs::File;
use std::io::{BufReader, BufWriter, Write as _};

use arrow_array::RecordBatch;
use arrow_ipc::reader::{FileReader, StreamReader};
use arrow_ipc::writer::{FileWriter, StreamWriter};
use arrow_schema::SchemaRef;

use plenora_io_core::descriptor::FormatDescriptor;
use plenora_io_core::driver::{
    FormatDriver, FormatWriter, LayerReader, OpenDatasetHandle, Published, ReadOptions, Sink,
    Source, WriteOptions,
};
use plenora_io_core::loss::LossReport;
use plenora_io_core::loss_table::{self, NativeDriver, TransportDirection};

use plenora_io_core::publish::StagedFile;
use plenora_io_core::request::ReadRequest;
use plenora_io_core::{with_write_validation, WritePlan};
use plenora_io_model::contract::{FieldId, GeometryColumnContract, LayerContract, LayerId};

use plenora_io_model::crs::CrsResolution;
use plenora_io_model::geometry::{
    is_geometry_field, read_geometry_contract_metadata, validate_contract_version,
    validate_geometry_field_identity, PLENORA_CONTRACT_VERSION_KEY,
};
use plenora_io_model::{PlenoraIoError, PublicMessage, Result};

fn err(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("ipc", reason)
}

use plenora_io_core::registry::descrittori::ipc::DESCRIPTOR;

/// Quale serializzazione porta un file, letta dai **byte** e non dal nome.
///
/// Il contenitore `file` porta `ARROW1` in testa; il flusso no, comincia
/// direttamente con un messaggio. E' il discriminante che la specifica Arrow
/// definisce, ed e' l'unico che non si possa sbagliare rinominando un file.
///
/// Il suffisso resta dichiarato in `recognised_suffixes` e serve a scegliere il
/// **driver** quando il formato non e' dichiarato; a scegliere la
/// serializzazione dentro il driver servono i byte. Sono due domande, e
/// tenerle separate e' la stessa regola per cui `io.convert` pretende i formati
/// espliciti invece di dedurli dalle estensioni.
///
/// # Errors
///
/// Quando il file non si apre.
pub fn serializzazione_del_file(percorso: impl Into<SourceData>) -> Result<Serializzazione> {
    let mut file = percorso.into().open()?;
    let mut magic = [0_u8; 6];
    // Due rami con lo stesso esito, e la ragione e' la stessa: cio' che non
    // comincia con `ARROW1` -- perche' porta altri byte, o perche' di byte non
    // ne ha abbastanza -- non e' il contenitore. Se non e' nemmeno un flusso
    // valido, lo dira' la prevalidazione con il proprio messaggio: non e'
    // questa funzione a decidere se il file sia buono, solo che cosa dichiari
    // di essere.
    match std::io::Read::read_exact(&mut file, &mut magic) {
        Ok(()) if magic == *b"ARROW1" => Ok(Serializzazione::File),
        _ => Ok(Serializzazione::Flusso),
    }
}

/// Le due disposizioni dei byte che Arrow IPC definisce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serializzazione {
    /// `ARROW1` in testa e in coda, con il footer che indicizza i blocchi.
    File,
    /// Una sequenza di messaggi, senza footer: nessun accesso casuale.
    Flusso,
}

impl Serializzazione {
    fn validate(self, source: &SourceData, row_limit: Option<u64>) -> Result<()> {
        match self {
            Self::File => {
                driver_common::prevalida_arrow::valida_file_ipc_prefix("arrow", source, row_limit)
            }
            Self::Flusso => {
                driver_common::prevalida_arrow::valida_flusso_ipc_prefix("arrow", source, row_limit)
            }
        }
    }

    /// Il content type registrato da `ARROW-INTERCHANGE-1.0 §1`.
    ///
    /// Sta qui e non nella CLI perche' il nome deve avere un posto solo: il
    /// driver sceglie la serializzazione e il driver la nomina. Due tabelle --
    /// una che sceglie e una che riferisce -- divergerebbero in silenzio, e chi
    /// sceglie il lettore sul content type aprirebbe con lo strumento
    /// sbagliato.
    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::File => "application/vnd.apache.arrow.file",
            Self::Flusso => "application/vnd.apache.arrow.stream",
        }
    }
}

/// Sorgente aperta e prevalidata, prima di ogni ingresso nel decoder Arrow.
struct IpcAperto {
    source: SourceData,
    serializzazione: Serializzazione,
}
impl IpcAperto {
    fn new(source: &SourceData, row_limit: Option<u64>) -> Result<Self> {
        let source = source.clone().pin_with(apri_file)?;
        let serializzazione = serializzazione_del_file(&source)?;
        serializzazione.validate(&source, row_limit)?;
        Ok(Self {
            source,
            serializzazione,
        })
    }
}

pub struct IpcDriver;

impl FormatDriver for IpcDriver {
    fn descriptor(&self) -> &FormatDescriptor {
        &DESCRIPTOR
    }

    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>> {
        let aperto = std::cell::RefCell::new(None);
        let path = source
            .into_data_observed(self.descriptor(), &mut opts, |path, options| {
                *aperto.borrow_mut() = Some(IpcAperto::new(path, options.row_limit)?);
                Ok(())
            })
            .map_err(|error| driver_common::structure::con_formato_atteso("ipc", error))?;
        // FZ-0: schema e buffer dichiarati vengono verificati **prima** che
        // arrow li converta. `try_new` restituisce `Result`, ma la conversione
        // dello schema e l'affettamento del corpo sono infallibili nel tipo e
        // panicano sull'input non conforme; la barriera `leggendo_arrow` sotto
        // resta come difesa in profondita', non come mitigazione.
        let IpcAperto {
            source,
            serializzazione,
        } = aperto
            .into_inner()
            .ok_or_else(|| err(&PublicMessage::Curated("stato IPC aperto assente")))?;
        let schema = plenora_io_core::driver::leggendo_arrow("arrow", || match serializzazione {
            Serializzazione::File => FileReader::try_new(source.open()?, None)
                .map(|lettore| lettore.schema())
                .map_err(|_| err(&PublicMessage::Curated("Arrow IPC non valido"))),
            Serializzazione::Flusso => StreamReader::try_new(BufReader::new(source.open()?), None)
                .map(|lettore| lettore.schema())
                .map_err(|_| err(&PublicMessage::Curated("flusso Arrow IPC non valido"))),
        })?;
        // Arrow Geometry Semantics 1.0, REJ-001/002: versione, vocabolario, CRS e
        // supporto nelle loro classi e nel loro ordine, prima di ogni altra lettura.
        plenora_io_model::vocabolario::verifica_schema(schema.as_ref())?;
        validate_contract_version(schema.as_ref())?;
        let canonical_version_present =
            schema.metadata().contains_key(PLENORA_CONTRACT_VERSION_KEY);
        let geometry_fields: Vec<(usize, &arrow_schema::FieldRef)> = schema
            .fields()
            .iter()
            .enumerate()
            .filter(|(_, field)| is_geometry_field(field))
            .collect();
        // REJ-002: i difetti di vocabolario di **ogni** campo geometria prima
        // del limite di supporto, che non deve coprirli.
        for (_, field) in &geometry_fields {
            validate_geometry_field_identity(field, canonical_version_present)?;
        }
        let received_schema = schema.clone();
        let primary = plenora_io_model::primary::PrimaryState::read(&schema)?;
        let geometry = primary
            .position(&schema)
            .map(|i| {
                let f = schema.field(i);
                let physical = u32::try_from(i).map_err(|_| {
                    err(&PublicMessage::Curated(
                        "indice geometrico non rappresentabile",
                    ))
                })?;
                let mut contract = GeometryColumnContract::wkb_passthrough(
                    FieldId(physical),
                    f.name(),
                    CrsResolution::Missing,
                    f.is_nullable(),
                );
                read_geometry_contract_metadata(f, &mut contract)?;
                Ok::<_, PlenoraIoError>(contract)
            })
            .transpose()?;
        let schema = plenora_io_model::primary::emit(&schema, primary.position(&schema))?;
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("layer")
            .to_owned();
        plenora_io_core::with_read_budget(
            Box::new(IpcDataset {
                path,
                received_schema,
                layers: vec![LayerContract {
                    id: LayerId(0),
                    name,
                    contract: driver_common::schema_assembly::contract(
                        &DESCRIPTOR,
                        schema,
                        geometry,
                    ),
                }],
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
        let path = self.prepare_sink(sink)?;
        if path.exists() {
            return Err(PlenoraIoError::destinazione_esistente());
        }
        if plan.layers.len() != 1 {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated("Arrow IPC: un solo layer per file"),
            ));
        }
        let layer = &plan.layers[0].contract;
        let schema = plenora_io_model::geometry::interchange_schema(layer)?;
        // Guardia del produttore: lo schema porta la versione, quindi vale la
        // verifica di `open` (REJ-001/002), qui prima dello staging: un file che
        // IO stesso rifiuterebbe in lettura non si produce in silenzio.
        plenora_io_model::vocabolario::verifica_schema(schema.as_ref())?;
        // La serializzazione richiesta. Il valore e' gia' stato validato da
        // `validate_write` contro lo schema delle opzioni -- `Enumerato(&["file",
        // "stream"])` -- quindi qui l'unico caso da decidere e' l'assenza, che
        // vale il default dichiarato.
        let flusso =
            match FormatOptions::new(&DESCRIPTOR, &opts.format_options).text("serialization") {
                Some("stream") => true,
                None | Some("file") => false,
                Some(_) => {
                    // Ramo difensivo: il validatore centrale ha gia' respinto ogni
                    // altro valore con il proprio token bounded.
                    return Err(PlenoraIoError::non_supportato_redatto(
                        &PublicMessage::Curated("Arrow IPC: serializzazione sconosciuta"),
                    ));
                }
            };
        // Lo staging non cambia con la serializzazione, ed e' il punto: i byte
        // si scrivono per intero in un file temporaneo e la pubblicazione e'
        // l'ultima operazione. Il flusso descrive **come** i byte sono
        // disposti, non quando diventano visibili -- la consegna resta atomica
        // sull'operazione in entrambe le forme.
        let staging = StagedFile::new(
            &path,
            opts.durable,
            opts.max_output_bytes(),
            opts.budget().context(),
        )?
        .for_dataset(*DESCRIPTOR.files())?;
        let scrittore = if flusso {
            ScrittoreIpc::Flusso(
                StreamWriter::try_new(BufWriter::new(staging.reopen()?), &schema)
                    .map_err(|_| err(&PublicMessage::Curated("apertura del writer IPC fallita")))?,
            )
        } else {
            ScrittoreIpc::File(
                FileWriter::try_new(BufWriter::new(staging.reopen()?), &schema)
                    .map_err(|_| err(&PublicMessage::Curated("apertura del writer IPC fallita")))?,
            )
        };
        with_write_validation(
            Box::new(IpcWriter {
                loss: loss_table::metadata_changes(
                    NativeDriver::Ipc,
                    TransportDirection::Write,
                    &layer.schema,
                    &schema,
                ),
                staging,
                writer: Some(scrittore),
                schema,
            }),
            self.descriptor(),
            plan,
            opts,
        )
    }
}

struct IpcDataset {
    path: SourceData,
    received_schema: SchemaRef,
    layers: Vec<LayerContract>,
}

impl OpenDatasetHandle for IpcDataset {
    fn layers(&self) -> &[LayerContract] {
        &self.layers
    }
    fn fidelity_assessment(&self) -> plenora_io_core::FidelityAssessment {
        DESCRIPTOR.fidelity_assessment()
    }
    fn native_read_loss(&self, _index: usize) -> LossReport {
        read_metadata_changes(&self.received_schema, &self.layers[0].contract.schema)
    }
    // Facciata delle prove legacy che accedono direttamente allo stato aperto.
    #[cfg(test)]
    #[allow(deprecated)]
    fn open_layer_reader(&self, request: &ReadRequest) -> Result<Box<dyn LayerReader>> {
        plenora_io_core::driver::prepare_layer(self, &DESCRIPTOR, request, false)?;
        let verified = plenora_io_core::driver::verify_layer(self, request)?;
        self.open_verified_reader(request, &verified)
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
        let projection = request.projected_fields.as_ref().map(|_| indices);
        // La riapertura di streaming valida e decodifica lo stesso handle:
        // il percorso puo' essere stato sostituito dopo inspect.
        let IpcAperto {
            source: path,
            serializzazione,
        } = IpcAperto::new(&self.path, request.scope.row_limit())?;
        let reader = plenora_io_core::driver::leggendo_arrow("arrow", move || {
            match serializzazione {
                Serializzazione::File => FileReader::try_new(path.open()?, None)
                    .map(|lettore| LettoreIpc::File {
                        lettore: Box::new(lettore),
                        proiezione: projection,
                    })
                    .map_err(|_| err(&PublicMessage::Curated("Arrow IPC non valido"))),
                // Entrambe le serializzazioni decodificano tutte le colonne:
                // il decoder deve verificare anche quelle escluse dal risultato.
                Serializzazione::Flusso => {
                    StreamReader::try_new(BufReader::new(path.open()?), None)
                        .map(|lettore| LettoreIpc::Flusso {
                            lettore: Box::new(lettore),
                            proiezione: projection,
                        })
                        .map_err(|_| err(&PublicMessage::Curated("flusso Arrow IPC non valido")))
                }
            }
        })?;
        let reopened = match &reader {
            LettoreIpc::File { lettore, .. } => lettore.schema(),
            LettoreIpc::Flusso { lettore, .. } => lettore.schema(),
        };
        plenora_io_model::vocabolario::verifica_schema(&reopened)?;
        if reopened != self.received_schema {
            return Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                "schema IPC cambiato alla riapertura",
            )));
        }
        Ok(Box::new(IpcReader {
            reader,
            layer,
            remaining: request.scope.remaining_rows(),
        }))
    }
}

// An explicit selection of the only geometry and its implicit selection
// express the same contract. Compare the selection before counting a removed
// Arrow key, while preserving explicit `none` and multi-geometry distinctions.
fn read_metadata_changes(
    before: &arrow_schema::Schema,
    after: &arrow_schema::Schema,
) -> plenora_io_core::LossReport {
    use plenora_io_model::primary::{PrimaryState, KEY};
    let sole_geometry = |schema: &arrow_schema::Schema| {
        schema
            .fields()
            .iter()
            .filter(|f| is_geometry_field(f))
            .count()
            == 1
    };
    let selected_name = |schema: &arrow_schema::Schema| {
        PrimaryState::read(schema)
            .ok()
            .and_then(|primary| primary.position(schema))
            .map(|index| schema.field(index).name().clone())
    };
    let mut compared = before.clone();
    if before.metadata().contains_key(KEY)
        && !after.metadata().contains_key(KEY)
        && sole_geometry(before)
        && sole_geometry(after)
        && selected_name(before).is_some()
        && selected_name(before) == selected_name(after)
    {
        let mut metadata = before.metadata().clone();
        metadata.remove(KEY);
        compared = compared.with_metadata(metadata);
    }
    loss_table::metadata_changes(
        NativeDriver::Ipc,
        TransportDirection::Read,
        &compared,
        after,
    )
}

/// Le due serializzazioni dietro la stessa interfaccia di lettura.
///
/// `Box` sul flusso perche' `StreamReader` e' molto piu' grande di
/// `FileReader`, e senza il riquadro l'enum costerebbe a entrambe la
/// dimensione della piu' grande.
enum LettoreIpc {
    File {
        lettore: Box<FileReader<SourceReader>>,
        proiezione: Option<Vec<usize>>,
    },
    Flusso {
        lettore: Box<StreamReader<BufReader<SourceReader>>>,
        /// Gli indici delle colonne richieste, applicati al batch invece che
        /// alla sorgente: il flusso non ha un indice da cui saltarle.
        proiezione: Option<Vec<usize>>,
    },
}

struct IpcReader {
    remaining: usize,
    reader: LettoreIpc,
    layer: LayerContract,
}

impl LayerReader for IpcReader {
    fn contract(&self) -> &LayerContract {
        &self.layer
    }
    fn next_batch(&mut self) -> Result<Option<RecordBatch>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let remaining = self.remaining;
        // Anche qui serve la barriera, non solo sullo schema: arrow decodifica
        // i buffer del batch a ogni `next()`, e un offset oltre la lunghezza
        // dichiarata panica in `arrow-buffer` invece di restituire un errore.
        //
        // Dopo un panico catturato il `FileReader` resta in uno stato non
        // definito. Non e' un problema: il chiamante riceve un errore e il
        // contratto di `LayerReader` non prevede di proseguire dopo un errore.
        let schema = self.layer.contract.schema.clone();
        let reader = &mut self.reader;
        plenora_io_core::driver::leggendo_arrow("arrow", move || match reader {
            LettoreIpc::File {
                lettore,
                proiezione,
            } => match lettore.next() {
                None => Ok(None),
                Some(Ok(b)) => valida_e_proietta(
                    b.slice(0, b.num_rows().min(remaining)),
                    proiezione.as_deref(),
                ),
                Some(Err(_)) => Err(err(&PublicMessage::Curated("batch IPC non leggibile"))),
            },
            LettoreIpc::Flusso {
                lettore,
                proiezione,
            } => match lettore.next() {
                None => Ok(None),
                Some(Ok(b)) => valida_e_proietta(
                    b.slice(0, b.num_rows().min(remaining)),
                    proiezione.as_deref(),
                ),
                Some(Err(_)) => Err(err(&PublicMessage::Curated("batch IPC non leggibile"))),
            },
        })?
        .map(|batch| {
            self.remaining = self.remaining.saturating_sub(batch.num_rows());
            RecordBatch::try_new_with_options(
                schema,
                batch.columns().to_vec(),
                &arrow_array::RecordBatchOptions::new().with_row_count(Some(batch.num_rows())),
            )
            .map_err(|_| err(&PublicMessage::Curated("schema IPC discorde")))
        })
        .transpose()
    }
}

// La proiezione non deve nascondere dati corrotti nelle colonne escluse.
fn valida_e_proietta(
    batch: RecordBatch,
    projection: Option<&[usize]>,
) -> Result<Option<RecordBatch>> {
    plenora_io_model::vocabolario::verifica_schema(&batch.schema())?;
    plenora_io_core::driver::validate_external_batch(&batch, plenora_io_model::ErrorPhase::Read)?;
    match projection {
        None => Ok(Some(batch)),
        Some(indices) => batch
            .project(indices)
            .map(Some)
            .map_err(|_| err(&PublicMessage::Curated("proiezione del batch IPC fallita"))),
    }
}

/// Le due serializzazioni dietro la stessa interfaccia di scrittura.
enum ScrittoreIpc {
    File(FileWriter<BufWriter<File>>),
    Flusso(StreamWriter<BufWriter<File>>),
}

impl ScrittoreIpc {
    fn scrivi(&mut self, batch: &RecordBatch) -> std::result::Result<(), arrow_schema::ArrowError> {
        match self {
            Self::File(w) => w.write(batch),
            Self::Flusso(w) => w.write(batch),
        }
    }

    /// Chiude la serializzazione e restituisce il flusso sottostante.
    ///
    /// Chiudere e' parte del formato, non una cortesia: il contenitore scrive
    /// il footer e il magic finale, il flusso il marcatore di fine. Un file a
    /// cui mancasse la chiusura sarebbe illeggibile in entrambi i casi, e in
    /// entrambi lo sarebbe **dopo** che la pubblicazione lo ha reso visibile.
    fn chiudi(self) -> Result<BufWriter<File>> {
        match self {
            Self::File(mut w) => {
                w.finish().map_err(|_| {
                    err(&PublicMessage::Curated("chiusura dello stream IPC fallita"))
                })?;
                w.into_inner()
                    .map_err(|_| err(&PublicMessage::Curated("recupero del writer IPC fallito")))
            }
            Self::Flusso(mut w) => {
                w.finish().map_err(|_| {
                    err(&PublicMessage::Curated("chiusura dello stream IPC fallita"))
                })?;
                w.into_inner()
                    .map_err(|_| err(&PublicMessage::Curated("recupero del writer IPC fallito")))
            }
        }
    }
}

struct IpcWriter {
    loss: LossReport,
    staging: StagedFile,
    writer: Option<ScrittoreIpc>,
    schema: SchemaRef,
}

impl FormatWriter for IpcWriter {
    fn write(&mut self, batch: &RecordBatch) -> Result<()> {
        plenora_io_core::driver::validate_external_batch(
            batch,
            plenora_io_model::ErrorPhase::Validate,
        )?;
        let batch = RecordBatch::try_new(self.schema.clone(), batch.columns().to_vec())
            .map_err(|_| err(&PublicMessage::Curated("retag del contratto IPC fallito")))?;
        self.writer
            .as_mut()
            .ok_or_else(|| err(&PublicMessage::Curated("writer chiuso")))?
            .scrivi(&batch)
            .map_err(|_| err(&PublicMessage::Curated("scrittura IPC fallita")))
    }

    fn finish(self: Box<Self>) -> Result<Published> {
        plenora_io_core::finalization::finish(
            &DESCRIPTOR,
            self,
            |mut this| {
                let w = this
                    .writer
                    .take()
                    .ok_or_else(|| err(&PublicMessage::Curated("writer già chiuso")))?;
                let mut inner = w.chiudi()?;
                inner.flush()?;
                drop(inner);

                Ok((this, ()))
            },
            |_| Ok(LossReport::default()),
            |(mut this, ())| {
                let (bytes, outcome) = this.staging.publish()?;

                Ok((
                    bytes,
                    outcome,
                    plenora_io_core::FidelityAssessment::lossless(),
                ))
            },
            |(this, ())| std::mem::take(&mut this.loss),
        )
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

//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsRepresentationCapabilities, CrsRepresentationState, CrsWriteSupport,
    FormatWriteCapabilities, NullabilitySupport, SinkPathConstraint, TypeCoercionPolicy,
    UTF8_FIELD_NAMES, WKB_EWKB_PASSTHROUGH_GEOMETRY,
};

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "ipc",
    &crate::dataset_files::FILE_SETS[9],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: footer IPC con gli offset dei blocchi.
    crate::NativeReadMode::StreamingRandom,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming),
    Some(crate::DeterminismLevel::Semantic),
    false,
    false,
    ReaderConcurrency::MultipleIndependentReaders,
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::Embedded, // il CRS viaggia nei metadati del campo
    Fidelity::Lossless,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: l'input e' binario, con prevalidazione dello schema.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: false,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::IPC.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::IPC.dimensions,
            ..WKB_EWKB_PASSTHROUGH_GEOMETRY
        },
        crs: CrsWriteSupport::EmbeddedOptional,
        crs_representations: CrsRepresentationCapabilities::new(
            CrsRepresentationState::Preserved,
            CrsRepresentationState::Preserved,
            CrsRepresentationState::Preserved,
        ),
        nullability: NullabilitySupport::Preserve,
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    OPZIONI,
    &["arrow", "arrows"],
    1,
    3,
    10,
);

/// Le due serializzazioni che Arrow IPC definisce, e come si scelgono.
///
/// # Perche' e' un'opzione di formato e non un campo dello schema d'ingresso
///
/// Perche' e' una proprieta' del **formato**, non dell'operazione: `io.read` e
/// `io.write` non cambiano semantica, cambia come i byte sono disposti. Il
/// catalogo pubblica le opzioni di formato driver per driver, quindi un
/// consumatore la trova dove cerca le altre -- e aggiungerla non tocca
/// `plenora-io-read-input-v1`, che e' un contratto pubblicato.
///
/// # Che cosa **non** cambia
///
/// La consegna resta atomica. Il formato a flusso si scrive per intero nello
/// staging e poi si pubblica, esattamente come il file: `stream` descrive la
/// disposizione dei byte, non il momento in cui diventano visibili. Chi legge
/// non vede un batch prima che l'operazione sia finita, e non lo vede in
/// nessuna delle due serializzazioni.
pub static OPZIONI: plenora_io_model::format_options::SchemaOpzioniFormato =
    plenora_io_model::format_options::SchemaOpzioniFormato::nuovo(&[
        plenora_io_model::format_options::OpzioneFormato {
            chiave: "serialization",
            fase: plenora_io_model::format_options::FaseOpzione::Scrittura,
            valore: plenora_io_model::format_options::ValoreAmmesso::Enumerato(&["file", "stream"]),
            predefinito: Some("file"),
            descrizione: "serializzazione IPC: contenitore `file` con footer, o flusso `stream`",
        },
    ]);

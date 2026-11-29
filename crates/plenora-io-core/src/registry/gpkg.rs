//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, NullabilitySupport, SinkPathConstraint,
    SinkPathReason, TypeCoercionPolicy, UTF8_FIELD_NAMES, WKB_PASSTHROUGH_GEOMETRY,
};
use plenora_io_model::crs::CrsDefinitionFormat;

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "gpkg",
    &crate::dataset_files::FILE_SETS[2],
    Direction::Bidirectional,
    ReadMode::StreamingSequential, // pagine keyset, O(batch)
    // INV-7: cursore keyset su rowid.
    crate::NativeReadMode::StreamingRandom,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming), // per batch, in transazione
    Some(crate::DeterminismLevel::Semantic),
    true,
    false,
    ReaderConcurrency::MultipleIndependentReaders,
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::OptionalRtreeIndex,
    CrsHandling::Embedded,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: l'input e' binario. La classificazione WKB e' bounded
    // (S11), ma questa capability parla del parsing degli input di testo.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: false,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::GPKG.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::GPKG.dimensions,
            ..WKB_PASSTHROUGH_GEOMETRY
        },
        crs: CrsWriteSupport::Embedded,
        crs_representations: CrsRepresentationCapabilities::new(
            CrsRepresentationState::Preserved,
            // Il verso opposto agli altri: qui e' l'identificatore a essere
            // conservato, e sono le altre due a ricavarsi da lui attraverso
            // `gpkg_spatial_ref_sys`.
            CrsRepresentationState::Derived(CrsDerivation::FromIdentifier),
            CrsRepresentationState::Derived(CrsDerivation::FromIdentifier),
        )
        // La colonna `definition` porta un WKT 1 (GPKG 1.3, tabella 21: OGC
        // 01-009), e il writer ci scrive solo quello. Una definizione in
        // un'altra grammatica non si scrive: la riga di `EPSG:4326`, che
        // `init_gpkg` registra sempre, ha il WKT canonico, ogni altra riga vale
        // `undefined` e la definizione non si rilegge. Fino alla rilettura 11
        // un PROJJSON finiva nella colonna, e la perdita si dichiarava derivata.
        .verbatim_solo(
            &[CrsDefinitionFormat::Wkt],
            CrsRepresentationState::Derived(CrsDerivation::SynthesizedFor {
                ids: SRS_CON_DEFINIZIONE_CANONICA,
            }),
        )
        // `organization` si scrive in maiuscolo (`register_srs`).
        .autorita_in_maiuscolo(),
        nullability: NullabilitySupport::FormatDefined,
        multi_layer: true,
        sink_path: SinkPathConstraint::Required {
            suffixes: &["gpkg"],
            reason: SinkPathReason::FormatSpecification,
        },
    }),
    // Il driver non interpreta alcuna format_option (L0.7): l'elenco vuoto
    // e' l'affermazione che qualunque chiave e' sconosciuta, non un'omissione.
    plenora_io_model::format_options::SchemaOpzioniFormato::VUOTO,
    &["gpkg"],
    1,
    6,
    10,
);

/// Gli identificatori la cui riga di `gpkg_spatial_ref_sys` il writer
/// registra sempre, con una definizione canonica.
pub const SRS_CON_DEFINIZIONE_CANONICA: &[&str] = &["EPSG:4326"];

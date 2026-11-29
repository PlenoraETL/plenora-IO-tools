//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::loss_table::NativeDriver;
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, SinkPathConstraint, TypeCoercionPolicy,
    UTF8_FIELD_NAMES, WKB_XY_XYZ_GEOMETRY,
};

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "kml",
    &crate::dataset_files::FILE_SETS[5],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: il parser riversa l'intera sorgente in uno spool all'apertura.
    crate::NativeReadMode::Materialized,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming),
    Some(crate::DeterminismLevel::Semantic),
    false,
    false,
    ReaderConcurrency::SingleActiveReader,
    crate::ProjectionSupport::None,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::FixedWgs84,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: il parsing XML non e' passato da S12.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: true,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::KML.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::KML.dimensions,
            ..WKB_XY_XYZ_GEOMETRY
        },
        crs: CrsWriteSupport::Fixed("OGC:CRS84"),
        crs_representations: CrsRepresentationCapabilities::new(
            // Nessuna rappresentazione conservata, e l'identificatore e'
            // ricavabile lo stesso: il formato fissa il proprio CRS, quindi
            // chi rilegge il file sa qual e' senza che noi lo scriviamo.
            CrsRepresentationState::Derived(CrsDerivation::FixedByFormat),
            CrsRepresentationState::Absent,
            CrsRepresentationState::Absent,
        ),
        nullability: crate::loss_table::native_nullability(NativeDriver::Kml),
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    // Il driver non interpreta alcuna format_option (L0.7): l'elenco vuoto
    // e' l'affermazione che qualunque chiave e' sconosciuta, non un'omissione.
    plenora_io_model::format_options::SchemaOpzioniFormato::VUOTO,
    &["kml", "kmz"],
    1,
    5,
    10,
);

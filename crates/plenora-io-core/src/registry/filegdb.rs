//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, GeometryWriteSupport, ReadMode,
    ReaderConcurrency, Runtime, WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, SinkPathConstraint, TypeCoercionPolicy,
    UTF8_FIELD_NAMES,
};
use plenora_io_model::contract::{GeometryEncoding, GeometryType, SpatialSemantics};
use plenora_io_model::format_options::{
    FaseOpzione, OpzioneFormato, SchemaOpzioniFormato, ValoreAmmesso,
};

pub const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[
    OpzioneFormato {
        chiave: "curve",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Enumerato(&["conserva", "linearizza", "rifiuta"]),
        predefinito: Some("conserva"),
        descrizione: "trattamento delle curve native",
    },
    OpzioneFormato {
        chiave: "curve.passo_gradi",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::RealePositivo,
        predefinito: Some("4.0"),
        descrizione: "passo angolare della linearizzazione in gradi",
    },
]);

pub const FILEGDB_GEOMETRY: GeometryWriteSupport = GeometryWriteSupport {
    supported: true,
    encodings: &[GeometryEncoding::Wkb],
    dimensions: crate::loss_table::FILEGDB.dimensions,
    spatial_semantics: &[SpatialSemantics::Geometry],
    geometry_types: &[
        GeometryType::Point,
        GeometryType::MultiPoint,
        GeometryType::MultiLineString,
        GeometryType::MultiPolygon,
    ],
    mixed_types: false,
    // Il FileGDB memorizza x poi y, easting o longitudine prima.
    axis_orders: crate::EAST_FIRST_AXIS_ORDERS,
};

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "filegdb",
    &crate::dataset_files::FILE_SETS[3],
    Direction::Bidirectional,
    ReadMode::Materializing,
    // INV-7: `for feature in layer.features()`, iteratore GDAL in avanti.
    crate::NativeReadMode::StreamingSequential,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming),
    Some(crate::DeterminismLevel::Semantic),
    true,
    true, // una .gdb è una directory
    ReaderConcurrency::SingleActiveReader,
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::Embedded,
    Fidelity::Conditional,
    Runtime::Gdal,
    // `hostile_input_hardened`: non dichiarato: il percorso passa da GDAL,
    // che non e' nostro e non e' strumentato.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: true,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::FILEGDB.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: FILEGDB_GEOMETRY,
        crs: CrsWriteSupport::Embedded,
        crs_representations: CrsRepresentationCapabilities::new(
            // Il secondo caso di `Derived` senza alcun `Preserved`: a
            // ricavarle non e' il nostro codice ma GDAL, che risolve il CRS
            // quando scrive il dataset.
            CrsRepresentationState::Derived(CrsDerivation::RuntimeResolved),
            CrsRepresentationState::Absent,
            CrsRepresentationState::Derived(CrsDerivation::RuntimeResolved),
        ),
        nullability: crate::loss_table::native_nullability(
            crate::loss_table::NativeDriver::FileGdb,
        ),
        multi_layer: true,
        sink_path: SinkPathConstraint::Free,
    }),
    SCHEMA_OPZIONI,
    &["gdb"],
    1,
    10,
    12,
);

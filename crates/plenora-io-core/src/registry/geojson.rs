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
    "geojson",
    &crate::dataset_files::FILE_SETS[4],
    Direction::Bidirectional,
    ReadMode::StreamingSequential, // array `features` scorso in streaming
    // INV-7: deserializer serde streaming direttamente nei builder.
    crate::NativeReadMode::StreamingSequential,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming), // feature-per-feature, niente buffering
    Some(crate::DeterminismLevel::Semantic),
    false,
    false,
    ReaderConcurrency::MultipleIndependentReaders,
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::FixedWgs84,
    // Finding #8 review 2026-08-15: dichiarare `Lossless` staticamente non
    // riflette il comportamento reale del driver, che non conserva `id`,
    // `bbox` ne' foreign members al re-encode (writer a riga 1088+ emette
    // solo `type`, `geometry` e `properties`). Il principio scritto in
    // `PRODUCT.md § LossReport — "un report vuoto significa 'nessuna`
    // perdita osservata', non `Lossless`" — vale anche qui: il descrittore
    // dichiara la classe potenziale, il `LossReport` dichiara le perdite
    // osservate.
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: la geometria si deserializza direttamente nell'AST, addebitando ogni
    // posizione e ogni figlia mentre serde le consegna (S12).
    true,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: true,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::GEOJSON.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::GEOJSON.dimensions,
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
        nullability: crate::loss_table::native_nullability(NativeDriver::GeoJson),
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    // Il driver non interpreta alcuna format_option (L0.7): l'elenco vuoto
    // e' l'affermazione che qualunque chiave e' sconosciuta, non un'omissione.
    plenora_io_model::format_options::SchemaOpzioniFormato::VUOTO,
    &["geojson", "json"],
    1,
    6,
    10,
);

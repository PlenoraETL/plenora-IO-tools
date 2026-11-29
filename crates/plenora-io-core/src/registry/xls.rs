//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsRepresentationCapabilities, CrsRepresentationState, CrsWriteSupport,
    FormatWriteCapabilities, NullabilitySupport, SinkPathConstraint, TypeCoercionPolicy,
    UTF8_FIELD_NAMES, WKB_PASSTHROUGH_GEOMETRY,
};
use plenora_io_model::format_options::{
    FaseOpzione, OpzioneFormato, SchemaOpzioniFormato, ValoreAmmesso,
};

/// Le `format_options` interpretate dal driver XLSX (L0.7, S6).
pub const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[
    OpzioneFormato {
        chiave: "geometry_encoding",
        fase: FaseOpzione::Scrittura,
        valore: ValoreAmmesso::Enumerato(&["wkt", "xy"]),
        predefinito: Some("wkt"),
        descrizione: "come scrivere la geometria: colonna WKT o colonne x/y",
    },
    OpzioneFormato {
        chiave: "sheet",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione:
            "nome esatto del foglio da leggere; in assenza valgono le regole comuni di selezione",
    },
    OpzioneFormato {
        chiave: "wkt_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna che contiene la geometria in WKT",
    },
    OpzioneFormato {
        chiave: "x_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna dell'ascissa, da usare insieme a y_column",
    },
    OpzioneFormato {
        chiave: "y_column",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "colonna dell'ordinata, da usare insieme a x_column",
    },
]);

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "xls",
    &crate::dataset_files::FILE_SETS[7],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: `infer_layout` restituisce lo spool completo prima che `open` costruisca il dataset.
    crate::NativeReadMode::Materialized,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Buffered),
    Some(crate::DeterminismLevel::Semantic),
    false, // Il writer produce un solo foglio; il reader enumera l'intero workbook.
    false,
    ReaderConcurrency::SingleActiveReader,
    crate::ProjectionSupport::None,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::None,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: come CSV: le celle WKT passano dall'analisi progressiva (S12).
    true,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: false,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::XLS.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::XLS.dimensions,
            ..WKB_PASSTHROUGH_GEOMETRY
        },
        crs: CrsWriteSupport::None,
        crs_representations: CrsRepresentationCapabilities::new(
            CrsRepresentationState::Absent,
            CrsRepresentationState::Absent,
            CrsRepresentationState::Absent,
        ),
        nullability: NullabilitySupport::FormatDefined,
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    SCHEMA_OPZIONI,
    &["xlsx"],
    1,
    5,
    10,
);

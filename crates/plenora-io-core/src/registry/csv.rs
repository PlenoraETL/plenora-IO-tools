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

/// Le `format_options` interpretate dal driver CSV (L0.7, S6).
///
/// La geometria in lettura si dichiara con `wkt_column`, oppure con la coppia
/// `x_column`/`y_column`: lo schema elenca le chiavi, il vincolo che siano
/// mutuamente esclusive resta nel driver perche' e' una relazione fra chiavi,
/// non una proprieta' di un valore.
pub const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[
    OpzioneFormato {
        chiave: "delimiter",
        fase: FaseOpzione::Entrambe,
        valore: ValoreAmmesso::Carattere,
        predefinito: Some(","),
        descrizione: "separatore di campo ASCII, esclusi virgolette, CR e LF",
    },
    OpzioneFormato {
        chiave: "geometry_encoding",
        fase: FaseOpzione::Scrittura,
        valore: ValoreAmmesso::Enumerato(&["wkt", "xy"]),
        predefinito: Some("wkt"),
        descrizione: "come scrivere la geometria: colonna WKT o colonne x/y",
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
    "csv",
    &crate::dataset_files::FILE_SETS[0],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: `read_record` riga per riga, canale a profondita' 2.
    crate::NativeReadMode::StreamingSequential,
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
    CrsHandling::None,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: le celle WKT passano da `parse_wkt_bounded`, che applica byte,
    // componenti e profondita' mentre consuma il testo (S12).
    true,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: false,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::CSV.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::CSV.dimensions,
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
    &["csv"],
    1,
    6,
    10,
);

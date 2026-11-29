//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, SinkPathConstraint, TypeCoercionPolicy,
    UTF8_FIELD_NAMES, WKB_XY_XYZ_GEOMETRY,
};
use plenora_io_model::crs::CrsDefinitionFormat;

pub const WGS84_ESRI_WKT: &str = "GEOGCS[\"WGS 84\",DATUM[\"D_WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"Degree\",0.0174532925199433],AUTHORITY[\"EPSG\",\"4326\"]]";

/// Gli identificatori per cui il writer sintetizza la definizione.
///
/// Una lista sola, usata da `definition_for_write`, che la scrive nel
/// `GEODATA`, e dalla capability `crs_id`, che la dichiara.
pub const CRS_CON_DEFINIZIONE_SINTETIZZATA: &[&str] = &["EPSG:4326", "OGC:CRS84"];

/// Le grammatiche che il `GEODATA` porta tali e quali.
pub const GRAMMATICHE_DEL_GEODATA: &[CrsDefinitionFormat] =
    &[CrsDefinitionFormat::Wkt, CrsDefinitionFormat::Wkt2];

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "dxf",
    &crate::dataset_files::FILE_SETS[6],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: il parser riversa l'intera sorgente in uno spool all'apertura.
    crate::NativeReadMode::Materialized,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Buffered),
    Some(crate::DeterminismLevel::Semantic),
    false,
    false,
    ReaderConcurrency::SingleActiveReader,
    crate::ProjectionSupport::None,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::Embedded,
    Fidelity::Approximating,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: il parser DXF non e' passato da S12. Ha le sue difese
    // -- barriera anti-panic e tetti a valle -- e questa capability non le
    // riassume.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: true,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::DXF.allowed_types,
        type_coercion: TypeCoercionPolicy::LossReported,
        attributes: AttributeWriteSupport::LossReported,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::DXF.dimensions,
            ..WKB_XY_XYZ_GEOMETRY
        },
        crs: CrsWriteSupport::Embedded,
        crs_representations: CrsRepresentationCapabilities::new(
            // L'identificatore si rilegge dal GEODATA incorporato. A
            // differenza dello Shapefile, un piano che non porta ne' WKT ne'
            // un identificatore sintetizzabile viene **rifiutato** invece che
            // scritto senza: quando la scrittura avviene, la definizione c'e'.
            CrsRepresentationState::Derived(CrsDerivation::FromDefinition {
                synthesized_for: CRS_CON_DEFINIZIONE_SINTETIZZATA,
                synthesized_wkt: WGS84_ESRI_WKT,
            }),
            CrsRepresentationState::Absent,
            CrsRepresentationState::Preserved,
        )
        // Il `GEODATA` conserva il WKT; un PROJJSON e' sostituito dal WKT che
        // il writer sintetizza per l'identificatore, o la scrittura si rifiuta.
        .verbatim_solo(
            GRAMMATICHE_DEL_GEODATA,
            CrsRepresentationState::Derived(CrsDerivation::FromIdentifier),
        ),
        nullability: crate::loss_table::native_nullability(crate::loss_table::NativeDriver::Dxf),
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    // Il driver non interpreta alcuna format_option (L0.7): l'elenco vuoto
    // e' l'affermazione che qualunque chiave e' sconosciuta, non un'omissione.
    plenora_io_model::format_options::SchemaOpzioniFormato::VUOTO,
    &["dxf"],
    1,
    5,
    10,
);

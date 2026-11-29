//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, SinkPathConstraint, SinkPathReason,
    TypeCoercionPolicy, DBF_FIELD_NAMES, WKB_SINGLE_TYPE_ALL_DIMENSIONS_GEOMETRY,
};
use plenora_io_model::crs::CrsDefinitionFormat;
use plenora_io_model::format_options::{
    FaseOpzione, OpzioneFormato, SchemaOpzioniFormato, ValoreAmmesso,
};

pub const CODIFICHE_SCELTA: &[&str] = &[
    "utf-8",
    "iso-8859-1",
    "ascii",
    "windows-1250",
    "windows-1251",
    "windows-1252",
    "windows-1253",
    "windows-1254",
    "windows-1255",
    "windows-1256",
    "windows-1257",
    "windows-1258",
];

pub const DIRECTORY_DATASET_MODE: &str = "shapefile_directory_dataset";

pub const LOOSE_SET_MODE: &str = "loose_shapefile_set";

pub const MAX_ROW_DIAGNOSTICS_EXAMPLES_LIMIT: u64 = 64;

/// Gli identificatori per cui il writer **sintetizza** una definizione, e
/// quindi scrive il `.prj` anche senza WKT in ingresso.
///
/// La lista e' una sola, e la usano due posti: `wkt_for_id`, che scrive, e la
/// capability `crs_id`, che dichiara. Tenerne due copie vorrebbe dire che il
/// giorno in cui una cresce l'altra mente, e mentirebbe proprio sulla domanda
/// «l'identificatore e' ricavabile dal file?».
pub const CRS_CON_DEFINIZIONE_SINTETIZZATA: &[&str] = &["EPSG:4326", "OGC:CRS84"];

/// WKT standard per WGS84 (accettato da GDAL), usato per il `.prj` quando la
/// sorgente dà solo il codice autorità e non una definizione WKT.
pub const WGS84_WKT: &str = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]";

/// Le `format_options` interpretate dal driver Shapefile (L0.7, S6).
///
/// Gli estremi di `row_diagnostics.examples_limit` sono gli stessi che il
/// driver applica: dichiararli qui non sposta il controllo, lo rende leggibile
/// prima di aprire il file.
pub const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[
    OpzioneFormato {
        chiave: "publish_mode",
        fase: FaseOpzione::Scrittura,
        valore: ValoreAmmesso::Enumerato(&[DIRECTORY_DATASET_MODE, LOOSE_SET_MODE]),
        predefinito: None,
        descrizione: "forma di pubblicazione; .shp.d si deduce, .shp va accettata",
    },
    OpzioneFormato {
        chiave: "encoding",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Enumerato(CODIFICHE_SCELTA),
        predefinito: None,
        descrizione: "codifica del testo DBF scelta da chi legge; vince su .cpg e LDID",
    },
    OpzioneFormato {
        chiave: "row_diagnostics.examples_limit",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Intero {
            minimo: 1,
            massimo: MAX_ROW_DIAGNOSTICS_EXAMPLES_LIMIT,
        },
        predefinito: Some("64"),
        descrizione: "numero massimo di righe di esempio per diagnostica",
    },
    OpzioneFormato {
        chiave: "row_diagnostics.key_field",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Testo,
        predefinito: None,
        descrizione: "campo DBF usato come chiave nelle diagnostiche di riga",
    },
    OpzioneFormato {
        chiave: "row_diagnostics.key_policy",
        fase: FaseOpzione::Lettura,
        valore: ValoreAmmesso::Enumerato(&["emit", "redact"]),
        predefinito: None,
        descrizione:
            "chiave sempre redatta; emit alias di redact; richiede row_diagnostics.key_field",
    },
]);

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "shp",
    &crate::dataset_files::FILE_SETS[1],
    Direction::Bidirectional,
    ReadMode::StreamingSequential,
    // INV-7: una sola `seek` per saltare l'header, poi sequenziale.
    crate::NativeReadMode::StreamingSequential,
    // Il drenaggio e lo spool sono dell'adapter comune, non di
    // questo driver: `BudgetedReader` li impone a tutti.
    crate::DeliverySemantics::OperationAtomic,
    crate::BufferingStrategy::AdaptiveMemoryThenDisk,
    crate::DeterminismLevel::Semantic,
    Some(WriteMode::Streaming),
    Some(crate::DeterminismLevel::Semantic),
    false,
    true, // .shp/.shx/.dbf/.prj
    ReaderConcurrency::MultipleIndependentReaders,
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::None,
    crate::SpatialPruningSupport::None,
    CrsHandling::Embedded,
    Fidelity::Conditional,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: l'input e' binario e ha la sua prevalidazione
    // strutturale, che e' un'altra garanzia e non questa.
    false,
    // `spec_version_supported`: il formato non si versiona in un modo che
    // il driver possa dichiarare per intero.
    None,
    Some(FormatWriteCapabilities {
        requires_geometry: true,
        field_names: DBF_FIELD_NAMES,
        allowed_types: crate::loss_table::SHP.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::SHP.dimensions,
            ..WKB_SINGLE_TYPE_ALL_DIMENSIONS_GEOMETRY
        },
        crs: CrsWriteSupport::Embedded,
        crs_representations: CrsRepresentationCapabilities::new(
            // L'identificatore si rilegge dal `.prj`, e il `.prj` c'e' se la
            // sorgente porta un WKT oppure se l'identificatore e' uno di
            // quelli che il writer sa sintetizzare. Fuori da questi due casi
            // non viene scritto niente da cui ricavarlo.
            CrsRepresentationState::Derived(CrsDerivation::FromDefinition {
                synthesized_for: CRS_CON_DEFINIZIONE_SINTETIZZATA,
                synthesized_wkt: WGS84_WKT,
            }),
            CrsRepresentationState::Absent,
            CrsRepresentationState::Preserved,
        )
        // Il `.prj` conserva il WKT; un PROJJSON e' sostituito dal WKT che il
        // writer sintetizza per l'identificatore, o la scrittura si rifiuta.
        .verbatim_solo(
            GRAMMATICHE_DEL_PRJ,
            CrsRepresentationState::Derived(CrsDerivation::FromIdentifier),
        ),
        nullability: crate::loss_table::native_nullability(crate::loss_table::NativeDriver::Shp),
        multi_layer: false,
        sink_path: SinkPathConstraint::Required {
            suffixes: &["shp", "shp.d"],
            reason: SinkPathReason::CompanionFiles,
        },
    }),
    SCHEMA_OPZIONI,
    &["shp", "shp.d"],
    1,
    9,
    10,
);

/// Le grammatiche che il `.prj` porta tali e quali: il WKT, in una delle due
/// versioni che il lettore legge.
pub const GRAMMATICHE_DEL_PRJ: &[CrsDefinitionFormat] =
    &[CrsDefinitionFormat::Wkt, CrsDefinitionFormat::Wkt2];

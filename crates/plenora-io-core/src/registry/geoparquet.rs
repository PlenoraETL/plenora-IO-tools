//! Metadati statici condivisi dal riconoscimento e dal driver.

use crate::descriptor::{
    CrsHandling, Direction, Fidelity, FormatDescriptor, ReadMode, ReaderConcurrency, Runtime,
    WriteMode,
};
use crate::{
    AttributeWriteSupport, CrsDerivation, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, FormatWriteCapabilities, NullabilitySupport, SinkPathConstraint,
    TypeCoercionPolicy, UTF8_FIELD_NAMES, WKB_PASSTHROUGH_GEOMETRY,
};
use plenora_io_model::crs::CrsDefinitionFormat;
use plenora_io_model::format_options::{
    FaseOpzione, OpzioneFormato, SchemaOpzioniFormato, ValoreAmmesso,
};

/// Le `format_options` interpretate dal driver `GeoParquet` (L0.7, S6).
///
/// `uncompressed` e `none` sono due nomi dello stesso esito e restano
/// entrambi: erano gia' accettati, toglierne uno sarebbe una rottura di
/// contratto travestita da pulizia dello schema.
pub const SCHEMA_OPZIONI: SchemaOpzioniFormato = SchemaOpzioniFormato::nuovo(&[OpzioneFormato {
    chiave: "compression",
    fase: FaseOpzione::Scrittura,
    valore: ValoreAmmesso::Enumerato(&[
        "brotli",
        "gzip",
        "lz4",
        "none",
        "snappy",
        "uncompressed",
        "zstd",
    ]),
    predefinito: Some("snappy"),
    descrizione: "codec di compressione delle pagine",
}]);

pub static DESCRIPTOR: FormatDescriptor = FormatDescriptor::const_new(
    "geoparquet",
    &crate::dataset_files::FILE_SETS[8],
    Direction::Bidirectional,
    ReadMode::StreamingColumnar,
    // INV-7: row group indirizzabili, `SeekFrom::Start` sugli offset del footer.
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
    ReaderConcurrency::MultipleIndependentReaders, // Parquet è seekable
    crate::ProjectionSupport::Exact,
    crate::PredicatePruningSupport::NumericMinMaxStatistics,
    crate::SpatialPruningSupport::BoundingBoxStatistics,
    CrsHandling::Embedded,
    Fidelity::Lossless,
    Runtime::PureRust,
    // `hostile_input_hardened`: non dichiarato: l'input e' binario, con prevalidazione delle pagine.
    false,
    // `spec_version_supported`: GeoParquet 1.1.0. Il validatore accetta
    // esattamente 1.0.0 e 1.1.0 -- i due valori che gli schemi ufficiali
    // fissano -- e oltre rifiuta come funzionalita' non supportata. Il campo
    // dice al consumatore dove il supporto finisce, invece di lasciarglielo
    // dedurre dal fatto che il formato compare nel catalogo.
    Some("1.1.0"),
    Some(FormatWriteCapabilities {
        requires_geometry: false,
        field_names: UTF8_FIELD_NAMES,
        allowed_types: crate::loss_table::GEOPARQUET.allowed_types,
        type_coercion: TypeCoercionPolicy::Reject,
        attributes: AttributeWriteSupport::All,
        geometry: crate::GeometryWriteSupport {
            dimensions: crate::loss_table::GEOPARQUET.dimensions,
            ..WKB_PASSTHROUGH_GEOMETRY
        },
        // Un CRS risolto, oppure `crs: null` per un `missing`: e' cosi' che
        // GeoParquet 1.1 dice «CRS ignoto». Il dichiarato ma non risolto non
        // ha un modo conforme di essere scritto, e si rifiuta.
        crs: CrsWriteSupport::EmbeddedOrUnknown,
        crs_representations: CrsRepresentationCapabilities::new(
            CrsRepresentationState::Preserved,
            // L'SRID non viene scritto: il metadato `geo` non ha un posto dove
            // metterlo. E' pero' **ricavabile**, perche' l'identificatore c'e'
            // e il lettore ne toglie il prefisso `EPSG:`. E' la stessa forma
            // del GeoPackage, e la categoria giusta e' quella derivata:
            // `absent` direbbe a chi automatizza che l'SRID va riportato da
            // fuori, e non e' vero.
            CrsRepresentationState::Derived(CrsDerivation::FromIdentifier),
            // La definizione PROJJSON **si conserva**: il writer la scrive nel
            // metadato `geo` verbatim. Le altre no. Un WKT con `OGC:CRS84` o
            // `EPSG:4326` esce come campo `crs` omesso, cioe' CRS84 senza
            // definizione, e la perdita e' `crs_definition_not_preserved_absent`;
            // con ogni altro identificatore, o senza, la scrittura si rifiuta.
            // Fino alla rilettura 10 la capability diceva `Preserved` senza
            // condizioni, e il WKT spariva in una conversione `lossless`.
            CrsRepresentationState::Preserved,
        )
        .verbatim_solo(
            &[CrsDefinitionFormat::Projjson],
            CrsRepresentationState::Absent,
        )
        // Senza PROJJSON l'identificatore non ha dove stare: il campo `crs` si
        // omette, e il file si rilegge `OGC:CRS84`. `EPSG:4326` e' un altro
        // identificatore (GEO-005), e va riportato da fuori: `absent`. Fino
        // alla rilettura 11 la conversione si dichiarava `lossless`.
        .identificatore_senza_definizione(&["OGC:CRS84"], CrsRepresentationState::Absent),
        nullability: NullabilitySupport::Preserve,
        multi_layer: false,
        sink_path: SinkPathConstraint::Free,
    }),
    SCHEMA_OPZIONI,
    &["parquet"],
    1,
    5,
    9,
);

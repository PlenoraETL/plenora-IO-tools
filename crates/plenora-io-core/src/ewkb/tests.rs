//! Le prove di [`super`]: la conversione e' esatta, e il SRID non si perde in
//! silenzio.

use super::*;
use plenora_io_model::geometry::{PLENORA_ENCODING_KEY, PLENORA_SRID_KEY};

use arrow_array::BinaryArray;
use plenora_io_model::contract::{CoordinateDimensions, FieldId};
use plenora_io_model::crs::{CrsResolution, ResolvedCrs};
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::wkb::WkbCoordinate;

use crate::descriptor::FormatDescriptor;

fn limiti() -> WkbLimits {
    plenora_io_model::budget::PipelineLimits::default().wkb_limits()
}

fn coordinata(x: f64, y: f64) -> WkbCoordinate {
    WkbCoordinate {
        x,
        y,
        z: None,
        m: None,
    }
}

/// Un poligono con buco e un multipunto in un collection, con il SRID su ogni
/// livello come lo scrive `PostGIS` quando lo ripete.
fn geometria(srid: Option<i32>) -> WkbGeometry {
    let poligono = WkbGeometry {
        value: WkbValue::Polygon(vec![
            vec![
                coordinata(0.1, 0.2),
                coordinata(10.000_000_000_000_002, 0.2),
                coordinata(10.0, 10.0),
                coordinata(0.1, 0.2),
            ],
            vec![
                coordinata(1.0, 1.0),
                coordinata(2.0, 1.0),
                coordinata(2.0, 2.0),
                coordinata(1.0, 1.0),
            ],
        ]),
        dimensions: CoordinateDimensions::Xy,
        srid,
    };
    let punti = WkbGeometry {
        value: WkbValue::MultiPoint(vec![WkbGeometry {
            value: WkbValue::Point(coordinata(f64::MIN_POSITIVE, -0.0)),
            dimensions: CoordinateDimensions::Xy,
            srid: None,
        }]),
        dimensions: CoordinateDimensions::Xy,
        srid,
    };
    WkbGeometry {
        value: WkbValue::GeometryCollection(vec![poligono, punti]),
        dimensions: CoordinateDimensions::Xy,
        srid,
    }
}

/// La stessa geometria di [`geometria`] scritta byte per byte, senza passare
/// dall'encoder: little-endian, con il flag `0x2000_0000` e il SRID su
/// collection, poligono e multipunto quando `srid` c'e' (EWKB come lo ripete
/// `PostGIS`), WKB ISO quando manca.
fn a_mano(srid: Option<u32>) -> Vec<u8> {
    fn intestazione(byte: &mut Vec<u8>, tipo: u32, srid: Option<u32>) {
        byte.push(1);
        match srid {
            Some(srid) => {
                byte.extend_from_slice(&(tipo | 0x2000_0000).to_le_bytes());
                byte.extend_from_slice(&srid.to_le_bytes());
            }
            None => byte.extend_from_slice(&tipo.to_le_bytes()),
        }
    }
    fn punto(byte: &mut Vec<u8>, x: f64, y: f64) {
        byte.extend_from_slice(&x.to_le_bytes());
        byte.extend_from_slice(&y.to_le_bytes());
    }
    let mut byte = Vec::new();
    intestazione(&mut byte, 7, srid);
    byte.extend_from_slice(&2_u32.to_le_bytes());
    intestazione(&mut byte, 3, srid);
    byte.extend_from_slice(&2_u32.to_le_bytes());
    byte.extend_from_slice(&4_u32.to_le_bytes());
    punto(&mut byte, 0.1, 0.2);
    punto(&mut byte, 10.000_000_000_000_002, 0.2);
    punto(&mut byte, 10.0, 10.0);
    punto(&mut byte, 0.1, 0.2);
    byte.extend_from_slice(&4_u32.to_le_bytes());
    punto(&mut byte, 1.0, 1.0);
    punto(&mut byte, 2.0, 1.0);
    punto(&mut byte, 2.0, 2.0);
    punto(&mut byte, 1.0, 1.0);
    intestazione(&mut byte, 4, srid);
    byte.extend_from_slice(&1_u32.to_le_bytes());
    intestazione(&mut byte, 1, None);
    punto(&mut byte, f64::MIN_POSITIVE, -0.0);
    byte
}

#[test]
fn i_byte_scritti_a_mano_sono_la_geometria_di_riferimento() {
    assert_eq!(
        decode_wkb(&a_mano(Some(4326)), &limiti()).expect("ewkb"),
        geometria(Some(4326))
    );
    assert_eq!(
        decode_wkb(&a_mano(None), &limiti()).expect("iso"),
        geometria(None)
    );
}

fn contratto(crs_id: Option<&str>, srid: Option<i32>) -> GeometryColumnContract {
    let crs = crs_id.map_or(CrsResolution::Missing, |id| {
        CrsResolution::Resolved(ResolvedCrs::new(
            Some(id.to_owned()),
            plenora_io_model::crs::crs_kind_for_authority_id(id),
            None,
        ))
    });
    let mut contratto = GeometryColumnContract::wkb_xy(FieldId(0), "geom", crs, true);
    contratto.encoding = GeometryEncoding::Ewkb;
    contratto.srid = srid;
    contratto
}

fn schema_per(g: &GeometryColumnContract) -> SchemaRef {
    crate::test_contract::declared(
        Arc::new(Schema::new(vec![Field::new(
            "geom",
            DataType::Binary,
            true,
        )])),
        Some(g.clone()),
    )
    .schema
}
fn schema() -> SchemaRef {
    schema_per(&contratto(Some("EPSG:4326"), Some(4326)))
}

#[test]
fn large_binary_conversion_preserves_nulls_coordinates_and_storage_type() {
    let contract = contratto(Some("EPSG:4326"), Some(4326));
    let schema = crate::test_contract::declared(
        Arc::new(Schema::new(vec![Field::new(
            "geom",
            DataType::LargeBinary,
            true,
        )])),
        Some(contract.clone()),
    )
    .schema;
    let mut point = WkbGeometry {
        value: WkbValue::Point(coordinata(9.0, -0.0)),
        dimensions: CoordinateDimensions::Xy,
        srid: Some(4326),
    };
    let input = plenora_io_model::wkb::encode_wkb(&point, WkbFlavor::Ewkb).unwrap();
    point.srid = None;
    let expected = plenora_io_model::wkb::encode_wkb(&point, WkbFlavor::Iso).unwrap();
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![Arc::new(LargeBinaryArray::from(vec![
            Some(input.as_slice()),
            None,
        ]))],
    )
    .unwrap();
    let (_, _, conversion) = pianifica(&gpkg(), &schema, Some(&contract), limiti())
        .unwrap()
        .unwrap();
    let converted = conversion.converti(&batch).unwrap();
    let values = converted
        .column(0)
        .as_any()
        .downcast_ref::<LargeBinaryArray>()
        .unwrap();
    assert_eq!(values.len(), 2);
    assert_eq!(values.value(0), expected);
    assert!(values.is_null(1));
    assert_eq!(
        converted.schema().field(0).data_type(),
        &DataType::LargeBinary
    );
}

/// Un sink di prova: scrive la geometria come gli dice `geometry`.
fn descrittore(geometry: crate::descriptor::GeometryWriteSupport) -> FormatDescriptor {
    FormatDescriptor::const_new(
        "test",
        &crate::dataset_files::FILE_SETS[4],
        crate::descriptor::Direction::Bidirectional,
        crate::descriptor::ReadMode::StreamingSequential,
        // I tre assi di INV-7: il descrittore di prova dichiara la
        // combinazione che tutti i driver reali dichiarano.
        crate::descriptor::NativeReadMode::StreamingSequential,
        crate::descriptor::DeliverySemantics::OperationAtomic,
        crate::descriptor::BufferingStrategy::AdaptiveMemoryThenDisk,
        crate::descriptor::DeterminismLevel::Semantic,
        Some(crate::descriptor::WriteMode::Streaming),
        Some(crate::descriptor::DeterminismLevel::Semantic),
        false,
        false,
        crate::descriptor::ReaderConcurrency::MultipleIndependentReaders,
        crate::descriptor::ProjectionSupport::None,
        crate::descriptor::PredicatePruningSupport::None,
        crate::descriptor::SpatialPruningSupport::None,
        crate::descriptor::CrsHandling::Embedded,
        crate::descriptor::Fidelity::Conditional,
        crate::descriptor::Runtime::PureRust,
        // `hostile_input_hardened`: un descrittore di prova non parla di
        // input ostile: dichiara il valore che non afferma niente.
        false,
        // `spec_version_supported`: un descrittore di prova non parla di
        // nessun formato reale, quindi non ne dichiara la versione.
        None,
        Some(crate::descriptor::FormatWriteCapabilities {
            requires_geometry: false,
            field_names: crate::descriptor::DBF_FIELD_NAMES,
            allowed_types: crate::descriptor::SCALAR_TYPES,
            type_coercion: crate::descriptor::TypeCoercionPolicy::Reject,
            attributes: crate::descriptor::AttributeWriteSupport::All,
            geometry,
            crs: crate::descriptor::CrsWriteSupport::Embedded,
            crs_representations: crate::descriptor::CrsRepresentationCapabilities::new(
                crate::descriptor::CrsRepresentationState::Preserved,
                crate::descriptor::CrsRepresentationState::Preserved,
                crate::descriptor::CrsRepresentationState::Preserved,
            ),
            nullability: crate::descriptor::NullabilitySupport::Preserve,
            multi_layer: false,
            sink_path: crate::SinkPathConstraint::Free,
        }),
        plenora_io_model::format_options::SchemaOpzioniFormato::VUOTO,
        &["test"],
        1,
        1,
        1,
    )
}

fn gpkg() -> FormatDescriptor {
    descrittore(crate::descriptor::WKB_PASSTHROUGH_GEOMETRY)
}

#[test]
fn la_conversione_e_esatta_bit_per_bit() {
    let (schema_wkb, contratto_wkb, conversione) = pianifica(
        &gpkg(),
        &schema(),
        Some(&contratto(Some("EPSG:4326"), Some(4326))),
        limiti(),
    )
    .expect("pianificabile")
    .expect("da convertire");
    assert_eq!(contratto_wkb.encoding, GeometryEncoding::Wkb);
    assert_eq!(contratto_wkb.srid, None);
    let campo = schema_wkb.field(0);
    assert_eq!(
        campo
            .metadata()
            .get(PLENORA_ENCODING_KEY)
            .map(String::as_str),
        Some("wkb")
    );
    assert!(campo.metadata().get(PLENORA_SRID_KEY).is_none());
    assert_eq!(
        campo
            .metadata()
            .get("plenora.geometry.crs_id")
            .map(String::as_str),
        Some("EPSG:4326"),
        "le altre chiavi restano"
    );

    let ewkb = a_mano(Some(4326));
    let batch = RecordBatch::try_new(
        schema(),
        vec![Arc::new(BinaryArray::from(vec![
            Some(ewkb.as_slice()),
            None,
        ]))],
    )
    .expect("batch");
    let convertito = conversione.converti(&batch).expect("convertito");
    let colonna = convertito
        .column(0)
        .as_any()
        .downcast_ref::<BinaryArray>()
        .expect("binaria");
    let atteso = a_mano(None);
    assert_eq!(
        colonna.value(0),
        atteso.as_slice(),
        "WKB ISO delle stesse coordinate"
    );
    assert!(colonna.is_null(1), "un null resta null");
    // Il giro inverso: decodificato, e' la stessa geometria senza SRID, con
    // -0.0 e il subnormale intatti.
    assert_eq!(
        decode_wkb(colonna.value(0), &limiti()).expect("iso"),
        geometria(None)
    );
}

#[test]
fn un_srid_diverso_dal_crs_e_un_errore() {
    let errore = pianifica(
        &gpkg(),
        &schema_per(&contratto(Some("EPSG:3857"), Some(4326))),
        Some(&contratto(Some("EPSG:3857"), Some(4326))),
        limiti(),
    )
    .expect_err("SRID e CRS discordi");
    assert!(
        errore.to_string().contains("SRID EWKB diverso dal CRS"),
        "{errore}"
    );
}

#[test]
fn un_srid_senza_crs_che_lo_rappresenti_e_un_errore() {
    let mut senza = contratto(None, Some(4326));
    senza.crs = CrsResolution::Missing;
    let errore = pianifica(&gpkg(), &schema_per(&senza), Some(&senza), limiti())
        .expect_err("andrebbe perso");
    assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);
}

#[test]
fn senza_srid_si_converte_anche_senza_crs() {
    assert!(pianifica(
        &gpkg(),
        &schema_per(&contratto(None, None)),
        Some(&contratto(None, None)),
        limiti()
    )
    .expect("pianificabile")
    .is_some());
}

#[test]
fn un_payload_con_un_altro_srid_e_un_errore() {
    let (_, _, conversione) = pianifica(
        &gpkg(),
        &schema(),
        Some(&contratto(Some("EPSG:4326"), Some(4326))),
        limiti(),
    )
    .expect("pianificabile")
    .expect("da convertire");
    let altro = a_mano(Some(3003));
    let batch = RecordBatch::try_new(
        schema(),
        vec![Arc::new(BinaryArray::from(vec![Some(altro.as_slice())]))],
    )
    .expect("batch");
    let errore = conversione.converti(&batch).expect_err("SRID del payload");
    assert!(
        errore.to_string().contains("SRID del payload EWKB"),
        "{errore}"
    );
}

#[test]
fn un_sink_che_scrive_ewkb_non_converte() {
    let ipc = descrittore(crate::descriptor::WKB_EWKB_PASSTHROUGH_GEOMETRY);
    assert!(pianifica(
        &ipc,
        &schema(),
        Some(&contratto(Some("EPSG:4326"), Some(4326))),
        limiti()
    )
    .expect("pianificabile")
    .is_none());
}

#[test]
fn un_contratto_wkb_non_converte() {
    let mut wkb = contratto(Some("EPSG:4326"), None);
    wkb.encoding = GeometryEncoding::Wkb;
    assert!(pianifica(&gpkg(), &schema_per(&wkb), Some(&wkb), limiti())
        .expect("pianificabile")
        .is_none());
}

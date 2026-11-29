//! Gate trasversale sui descrittori reali. Questi test impediscono che un
//! singolo driver aggiri le invarianti comuni descritte in
//! `ENGINEERING.md § Interfaccia dei driver`,
//! `ENGINEERING.md § Pipeline di scrittura` e `PRODUCT.md § CRS`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::{BinaryArray, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use plenora_io_core::{
    validate_write, AttributeWriteSupport, CrsRepresentationCapabilities, CrsRepresentationState,
    CrsWriteSupport, DeterminismLevel, Direction, Fidelity, FormatDescriptor, FormatDriver,
    NullabilitySupport, PredicatePruningSupport, ProjectionSupport, ReadOptions, ReaderConcurrency,
    Runtime, Sink, Source, SpatialPruningSupport, TypeCoercionPolicy, WriteLayer, WriteOptions,
    WritePlan, ALL_GEOMETRY_TYPES,
};
use plenora_io_core::{BatchTarget, ProjectionMode, ReadRequest, ReadScope};
use plenora_io_model::contract::{
    CoordinateDimensions, DataContract, FieldId, GeometryColumnContract, GeometryEncoding,
    GeometryType, LayerId, SpatialSemantics,
};
use plenora_io_model::crs::{CrsKind, CrsResolution, ResolvedCrs};
use plenora_io_model::geometry::{
    with_geometry_contract_metadata, ARROW_EXTENSION_NAME_KEY, GEOARROW_WKB_EXTENSION,
};
/// Tetto di colonne, dai limiti della pipeline.
///
/// Era `colonne_predefinite()`: il tipo legacy non esiste piu' nel
/// percorso core/driver (S4.e).
/// La conformita' verifica le capability di scrittura, non lo schema delle
/// opzioni: nessuno di questi piani ne dichiara, e la mappa vuota e' valida
/// per tutti e dieci i driver.
fn senza_opzioni() -> std::collections::BTreeMap<String, String> {
    std::collections::BTreeMap::new()
}

fn colonne_predefinite() -> usize {
    usize::try_from(plenora_io_model::budget::PipelineLimits::default().max_columns())
        // Motivo fallback: Satura alla capacita della piattaforma quando il limite non e rappresentabile.
        .unwrap_or(usize::MAX)
}
use plenora_io_model::{CancellationToken, CapabilityReason};

const WGS84_WKT: &str = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433]]";

fn drivers() -> Vec<Box<dyn FormatDriver>> {
    vec![
        Box::new(driver_geoparquet::GeoParquetDriver),
        Box::new(driver_geojson::GeoJsonDriver),
        Box::new(driver_csv::CsvDriver),
        Box::new(driver_gpkg::GpkgDriver),
        Box::new(driver_shp::ShpDriver),
        Box::new(driver_kml::KmlDriver),
        Box::new(driver_xls::XlsDriver),
        Box::new(driver_dxf::DxfDriver),
        Box::new(driver_filegdb::FileGdbDriver),
        Box::new(driver_ipc::IpcDriver),
    ]
}

fn resolved(id: &str) -> CrsResolution {
    CrsResolution::resolved(ResolvedCrs::new(
        Some(id.to_owned()),
        CrsKind::Geographic,
        Some(WGS84_WKT.to_owned()),
    ))
}

fn valid_crs(descriptor: &FormatDescriptor) -> CrsResolution {
    match descriptor
        .write_capabilities()
        .expect("driver scrivibile senza capability")
        .crs
    {
        CrsWriteSupport::Fixed(id) => resolved(id),
        // `GeoParquet` conserva solo una definizione PROJJSON: il WKT di
        // `resolved` uscirebbe come perdita dichiarata, e il piano valido di
        // riferimento non ne ha. Il solo identificatore e' il caso comune.
        CrsWriteSupport::EmbeddedOrUnknown => CrsResolution::resolved(ResolvedCrs::new(
            Some("EPSG:4326".to_owned()),
            CrsKind::Geographic,
            None,
        )),
        CrsWriteSupport::Embedded | CrsWriteSupport::EmbeddedOptional | CrsWriteSupport::None => {
            resolved("EPSG:4326")
        }
    }
}

fn geometry_plan(
    descriptor: &FormatDescriptor,
    crs: CrsResolution,
    dimensions: CoordinateDimensions,
    encoding: GeometryEncoding,
    semantics: SpatialSemantics,
    geometry_types: Vec<GeometryType>,
) -> WritePlan {
    let mut geometry = GeometryColumnContract::wkb_xy(FieldId(0), "geometry", crs, true);
    geometry.dimensions = dimensions;
    geometry.encoding = encoding;
    geometry.spatial_semantics = semantics;
    geometry.srid = (encoding == GeometryEncoding::Ewkb).then_some(4326);
    geometry.set_exact_geometry_types(geometry_types);
    let base = Field::new("geometry", DataType::Binary, true).with_metadata(HashMap::from([(
        ARROW_EXTENSION_NAME_KEY.to_owned(),
        GEOARROW_WKB_EXTENSION.to_owned(),
    )]));
    let field = with_geometry_contract_metadata(&base, &geometry);
    WritePlan {
        layers: vec![WriteLayer {
            name: format!("{}_layer", descriptor.id()),
            contract: DataContract {
                schema: plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(
                    vec![field],
                ))),
                geometry: Some(geometry),
            },
        }],
    }
}

fn aggiorna_schema_del_piano(plan: &mut WritePlan) {
    let contract = &mut plan.layers[0].contract;
    let g = contract.geometry.as_ref().unwrap();
    let fields = contract
        .schema
        .fields()
        .iter()
        .map(|f| {
            if f.name() == &g.name {
                with_geometry_contract_metadata(f, g)
            } else {
                f.as_ref().clone()
            }
        })
        .collect::<Vec<_>>();
    contract.schema = Arc::new(Schema::new_with_metadata(
        fields,
        contract.schema.metadata().clone(),
    ));
}

fn valid_geometry_plan(descriptor: &FormatDescriptor) -> WritePlan {
    let support = descriptor
        .write_capabilities()
        .expect("driver scrivibile senza capability")
        .geometry;
    let dimensions = support
        .dimensions
        .iter()
        .copied()
        .find(|dimension| *dimension != CoordinateDimensions::Unknown)
        .or_else(|| support.dimensions.first().copied())
        .expect("driver del catalogo senza dimensioni geometriche");
    geometry_plan(
        descriptor,
        valid_crs(descriptor),
        dimensions,
        *support
            .encodings
            .first()
            .expect("driver del catalogo senza encoding geometrico"),
        *support
            .spatial_semantics
            .first()
            .expect("driver del catalogo senza semantica geometrica"),
        vec![GeometryType::Point],
    )
}

fn attribute_plan(layer_names: &[&str], field: &Field) -> WritePlan {
    WritePlan {
        layers: layer_names
            .iter()
            .map(|name| WriteLayer {
                name: (*name).to_owned(),
                contract: DataContract {
                    schema: Arc::new(Schema::new(vec![field.clone()])),
                    geometry: None,
                },
            })
            .collect(),
    }
}

fn assert_capability(
    driver: &str,
    result: plenora_io_model::Result<()>,
    expected: CapabilityReason,
) {
    assert!(
        matches!(
            result,
            Err(error) if error.capability_reason == Some(expected)
        ),
        "{driver}: atteso {expected:?}"
    );
}

#[test]
fn descriptor_matrix_is_internally_coherent() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        assert!(
            descriptor.descriptor_version() >= 5,
            "{}: descriptor legacy",
            descriptor.id()
        );
        assert!(
            descriptor.driver_version() >= 2,
            "{}: versione implementazione non aggiornata",
            descriptor.id()
        );
        assert_eq!(
            descriptor.write_mode().is_some(),
            descriptor.write_capabilities().is_some(),
            "{}: write mode e capability incoerenti",
            descriptor.id()
        );
        assert_eq!(
            descriptor.write_mode().is_some(),
            descriptor.write_determinism().is_some(),
            "{}: write mode e determinismo incoerenti",
            descriptor.id()
        );
        assert_ne!(
            descriptor.read_determinism(),
            DeterminismLevel::Unordered,
            "{}: sorgente locale dichiarata non ordinata senza snapshot remoto",
            descriptor.id()
        );
        if let Some(capabilities) = descriptor.write_capabilities() {
            assert_eq!(
                capabilities.geometry.supported,
                !capabilities.geometry.geometry_types.is_empty(),
                "{}: tipi geometrici e supporto incoerenti",
                descriptor.id()
            );
            let unique_types = capabilities
                .geometry
                .geometry_types
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>();
            assert_eq!(
                unique_types.len(),
                capabilities.geometry.geometry_types.len(),
                "{}: tipi geometrici duplicati",
                descriptor.id()
            );
            assert_eq!(
                descriptor.multi_layer(),
                capabilities.multi_layer,
                "{}: multi_layer incoerente",
                descriptor.id()
            );
            assert_ne!(
                descriptor.direction(),
                Direction::Read,
                "{}: capability di scrittura su driver read-only",
                descriptor.id()
            );
        }
    }
}

#[test]
fn pruning_capabilities_match_the_implemented_native_paths() {
    let mut predicate = Vec::new();
    let mut spatial = Vec::new();
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.predicate_pruning_support() != PredicatePruningSupport::None {
            predicate.push((descriptor.id(), descriptor.predicate_pruning_support()));
        }
        if descriptor.spatial_pruning_support() != SpatialPruningSupport::None {
            spatial.push((descriptor.id(), descriptor.spatial_pruning_support()));
        }
    }
    assert_eq!(
        predicate,
        vec![(
            "geoparquet",
            PredicatePruningSupport::NumericMinMaxStatistics,
        )]
    );
    assert_eq!(
        spatial,
        vec![
            ("geoparquet", SpatialPruningSupport::BoundingBoxStatistics,),
            ("gpkg", SpatialPruningSupport::OptionalRtreeIndex),
        ]
    );
}

#[test]
fn projection_contract_is_machine_readable_and_fail_closed() {
    let request = ReadRequest {
        layer: LayerId(0),
        projected_fields: Some(vec![FieldId(0)]),
        projection_mode: ProjectionMode::Required,
        pruning_predicate: None,
        spatial_pruning_hint: None,
        scope: ReadScope::default(),
        batch_target: BatchTarget::default(),
        cancellation: CancellationToken::default(),
    };
    let mut exact = Vec::new();
    for driver in drivers() {
        let descriptor = driver.descriptor();
        match descriptor.projection_support() {
            ProjectionSupport::Exact => {
                plenora_io_core::validate_read_projection(descriptor, &request)
                    // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
                    .unwrap_or_else(|error| panic!("{}: exact respinta: {error}", descriptor.id()));
                exact.push(descriptor.id());
            }
            ProjectionSupport::None => assert!(
                matches!(
                    plenora_io_core::validate_read_projection(descriptor, &request),
                    Err(error)
                        if error.code == plenora_io_model::IoErrorCode::ProjectionUnsupported
                            && error.driver.as_deref() == Some(descriptor.id())
                ),
                "{}: Required non respinta fail-closed",
                descriptor.id()
            ),
        }
    }
    exact.sort_unstable();
    assert_eq!(
        exact,
        vec![
            "csv",
            "filegdb",
            "geojson",
            "geoparquet",
            "gpkg",
            "ipc",
            "shp"
        ]
    );
}

#[test]
fn every_writable_driver_accepts_its_declared_baseline() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.write_capabilities().is_none() {
            continue;
        }
        validate_write(
            descriptor,
            &valid_geometry_plan(descriptor),
            colonne_predefinite(),
            &senza_opzioni(),
        )
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        .unwrap_or_else(|error| {
            panic!(
                "{}: il contratto baseline derivato dal descrittore è stato respinto: {error}",
                descriptor.id()
            )
        });
    }
}

#[test]
fn every_driver_rejects_invalid_layer_lifecycle() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.write_capabilities().is_none() {
            continue;
        }
        assert_capability(
            descriptor.id(),
            validate_write(
                descriptor,
                &WritePlan { layers: Vec::new() },
                colonne_predefinite(),
                &senza_opzioni(),
            ),
            CapabilityReason::EmptyWritePlan,
        );
        if descriptor.multi_layer() {
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(
                        &["duplicate", "duplicate"],
                        &Field::new("value", DataType::Utf8, true),
                    ),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::DuplicateLayerName,
            );
        } else {
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(&["one", "two"], &Field::new("value", DataType::Utf8, true)),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::MultipleLayers,
            );
        }
    }
}

/// Il profilo `EmbeddedOrUnknown`: `missing` si scrive, il dichiarato ma non
/// risolto si rifiuta prima di ogni effetto.
fn crs_risolto_o_ignoto_fails_closed(descriptor: &FormatDescriptor) {
    let support = descriptor
        .write_capabilities()
        .expect("driver scrivibile")
        .geometry;
    let piano = |crs| {
        geometry_plan(
            descriptor,
            crs,
            support.dimensions[0],
            support.encodings[0],
            support.spatial_semantics[0],
            vec![GeometryType::Point],
        )
    };
    assert!(
        validate_write(
            descriptor,
            &piano(CrsResolution::Missing),
            colonne_predefinite(),
            &senza_opzioni()
        )
        .is_ok(),
        "{} dichiara il CRS ignoto scrivibile ma rifiuta lo stato missing",
        descriptor.id()
    );
    assert_capability(
        descriptor.id(),
        validate_write(
            descriptor,
            &piano(CrsResolution::DeclaredButUnresolved(
                plenora_io_model::crs::RawCrs::from_authority_hint("EPSG:4326".to_owned()),
            )),
            colonne_predefinite(),
            &senza_opzioni(),
        ),
        CapabilityReason::CrsUnresolved,
    );
}

#[test]
fn crs_matrix_fails_closed() {
    let mut embedded = 0;
    let mut optional_embedded = 0;
    let mut embedded_or_unknown = 0;
    let mut fixed = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        let Some(capabilities) = descriptor.write_capabilities() else {
            continue;
        };
        if !capabilities.geometry.supported {
            continue;
        }
        match capabilities.crs {
            CrsWriteSupport::Embedded => {
                let support = capabilities.geometry;
                let plan = geometry_plan(
                    descriptor,
                    CrsResolution::Missing,
                    support.dimensions[0],
                    support.encodings[0],
                    support.spatial_semantics[0],
                    vec![GeometryType::Point],
                );
                assert_capability(
                    descriptor.id(),
                    validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                    CapabilityReason::CrsUnresolved,
                );
                embedded += 1;
            }
            CrsWriteSupport::Fixed(_) => {
                let support = capabilities.geometry;
                let plan = geometry_plan(
                    descriptor,
                    resolved("EPSG:3857"),
                    support.dimensions[0],
                    support.encodings[0],
                    support.spatial_semantics[0],
                    vec![GeometryType::Point],
                );
                assert_capability(
                    descriptor.id(),
                    validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                    CapabilityReason::ReprojectionRequired,
                );
                fixed += 1;
            }
            CrsWriteSupport::EmbeddedOptional => {
                let support = capabilities.geometry;
                let plan = geometry_plan(
                    descriptor,
                    CrsResolution::Missing,
                    support.dimensions[0],
                    support.encodings[0],
                    support.spatial_semantics[0],
                    vec![GeometryType::Point],
                );
                assert!(
                    validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni())
                        .is_ok(),
                    "{} dichiara CRS embedded opzionale ma rifiuta lo stato missing",
                    descriptor.id()
                );
                optional_embedded += 1;
            }
            CrsWriteSupport::EmbeddedOrUnknown => {
                crs_risolto_o_ignoto_fails_closed(descriptor);
                embedded_or_unknown += 1;
            }
            CrsWriteSupport::None => {}
        }
    }
    assert_eq!(
        embedded_or_unknown, 1,
        "il profilo CRS risolto-o-ignoto deve essere esercitato"
    );
    assert!(embedded >= 4, "copertura CRS embedded insufficiente");
    assert_eq!(
        optional_embedded, 1,
        "il profilo CRS embedded opzionale deve essere esercitato"
    );
    assert!(fixed >= 2, "copertura CRS fisso insufficiente");
}

#[test]
fn combined_crs_propagates_to_ipc_and_fails_closed_for_shapefile() {
    let ipc = driver_ipc::IpcDriver;
    let mut ipc_plan = valid_geometry_plan(ipc.descriptor());
    ipc_plan.layers[0].contract.geometry.as_mut().unwrap().srid = Some(3003);
    aggiorna_schema_del_piano(&mut ipc_plan);
    assert!(
        validate_write(
            ipc.descriptor(),
            &ipc_plan,
            colonne_predefinite(),
            &senza_opzioni()
        )
        .is_ok(),
        "IPC deve preservare crs_id e srid discordanti senza sceglierne uno"
    );

    let shp = driver_shp::ShpDriver;
    let mut shp_plan = valid_geometry_plan(shp.descriptor());
    shp_plan.layers[0].contract.geometry.as_mut().unwrap().srid = Some(3003);
    aggiorna_schema_del_piano(&mut shp_plan);
    assert_capability(
        "shp",
        validate_write(
            shp.descriptor(),
            &shp_plan,
            colonne_predefinite(),
            &senza_opzioni(),
        ),
        CapabilityReason::CrsRepresentationsInconsistent,
    );
}

// Una voce per driver: la lunghezza e' quella della matrice, non logica.
#[allow(clippy::too_many_lines)]
#[test]
fn every_writer_declares_the_reviewed_crs_representation_matrix() {
    use plenora_io_core::CrsDerivation;
    use plenora_io_model::crs::CrsDefinitionFormat;
    use CrsRepresentationState::{Absent, Derived, Preserved};

    // La matrice non dichiara piu' soltanto **se** una rappresentazione si
    // ricava, ma **da che cosa**: e' la parte che `Derived` da sola nascondeva,
    // e sono le liste dei driver a dire per quali identificatori la
    // definizione viene sintetizzata -- non una copia scritta qui, che
    // divergerebbe in silenzio.
    let da_definizione = |synthesized_for, synthesized_wkt| {
        Derived(CrsDerivation::FromDefinition {
            synthesized_for,
            synthesized_wkt,
        })
    };

    let expected = HashMap::from([
        (
            "ipc",
            CrsRepresentationCapabilities::new(Preserved, Preserved, Preserved),
        ),
        (
            "geoparquet",
            // La definizione si conserva solo PROJJSON: un WKT con un
            // identificatore CRS84 esce senza definizione (rilettura 10).
            CrsRepresentationCapabilities::new(
                Preserved,
                Derived(CrsDerivation::FromIdentifier),
                Preserved,
            )
            .verbatim_solo(&[CrsDefinitionFormat::Projjson], Absent)
            // Senza PROJJSON solo `OGC:CRS84` si rilegge uguale (rilettura 11).
            .identificatore_senza_definizione(&["OGC:CRS84"], Absent),
        ),
        (
            "gpkg",
            // La colonna `definition` porta solo un WKT 1: un'altra grammatica
            // si rilegge solo per le righe canoniche (rilettura 11).
            CrsRepresentationCapabilities::new(
                Preserved,
                Derived(CrsDerivation::FromIdentifier),
                Derived(CrsDerivation::FromIdentifier),
            )
            .verbatim_solo(
                &[CrsDefinitionFormat::Wkt],
                Derived(CrsDerivation::SynthesizedFor {
                    ids: driver_gpkg::SRS_CON_DEFINIZIONE_CANONICA,
                }),
            )
            // `organization` in maiuscolo: `epsg:4326` si rilegge `EPSG:4326`
            // (rilettura 12).
            .autorita_in_maiuscolo(),
        ),
        (
            "shp",
            // Il WKT si conserva; un PROJJSON e' sostituito dal WKT che il
            // writer sintetizza per l'identificatore (rilettura 10).
            CrsRepresentationCapabilities::new(
                da_definizione(
                    driver_shp::CRS_CON_DEFINIZIONE_SINTETIZZATA,
                    driver_shp::WGS84_WKT,
                ),
                Absent,
                Preserved,
            )
            .verbatim_solo(
                &[CrsDefinitionFormat::Wkt, CrsDefinitionFormat::Wkt2],
                Derived(CrsDerivation::FromIdentifier),
            ),
        ),
        (
            "dxf",
            // Il WKT si conserva; un PROJJSON e' sostituito dal WKT che il
            // writer sintetizza per l'identificatore (rilettura 10).
            CrsRepresentationCapabilities::new(
                da_definizione(
                    driver_dxf::CRS_CON_DEFINIZIONE_SINTETIZZATA,
                    driver_dxf::WGS84_ESRI_WKT,
                ),
                Absent,
                Preserved,
            )
            .verbatim_solo(
                &[CrsDefinitionFormat::Wkt, CrsDefinitionFormat::Wkt2],
                Derived(CrsDerivation::FromIdentifier),
            ),
        ),
        (
            "filegdb",
            CrsRepresentationCapabilities::new(
                Derived(CrsDerivation::RuntimeResolved),
                Absent,
                Derived(CrsDerivation::RuntimeResolved),
            ),
        ),
        (
            "geojson",
            CrsRepresentationCapabilities::new(
                Derived(CrsDerivation::FixedByFormat),
                Absent,
                Absent,
            ),
        ),
        (
            "kml",
            CrsRepresentationCapabilities::new(
                Derived(CrsDerivation::FixedByFormat),
                Absent,
                Absent,
            ),
        ),
        (
            "csv",
            CrsRepresentationCapabilities::new(Absent, Absent, Absent),
        ),
        (
            "xls",
            CrsRepresentationCapabilities::new(Absent, Absent, Absent),
        ),
    ]);

    for driver in drivers() {
        let descriptor = driver.descriptor();
        assert_eq!(
            descriptor.write_capabilities().unwrap().crs_representations,
            expected[descriptor.id()],
            "{} ha una capability CRS diversa dalla matrice revisionata",
            descriptor.id()
        );
    }
}

// La matrice copre in un solo test tutti gli assi di capability geometrica per
// ogni driver del catalogo: spezzarla perderebbe la garanzia che l'insieme sia
// esaustivo.
#[allow(clippy::too_many_lines)]
#[test]
fn geometry_capability_matrix_rejects_every_unsupported_axis() {
    let all_dimensions = [
        CoordinateDimensions::Xy,
        CoordinateDimensions::Xyz,
        CoordinateDimensions::Xym,
        CoordinateDimensions::Xyzm,
        CoordinateDimensions::Unknown,
    ];
    let all_encodings = [GeometryEncoding::Wkb, GeometryEncoding::Ewkb];
    let all_semantics = [SpatialSemantics::Geometry, SpatialSemantics::Geography];
    let (
        mut dimensions_checked,
        mut encodings_checked,
        mut semantics_checked,
        mut types_checked,
        mut unresolved_checked,
        mut mixed_checked,
        mut writable_geometry_profiles,
    ) = (0, 0, 0, 0, 0, 0, 0);

    for driver in drivers() {
        let descriptor = driver.descriptor();
        let Some(capabilities) = descriptor.write_capabilities() else {
            continue;
        };
        let support = capabilities.geometry;
        if !support.supported {
            continue;
        }
        writable_geometry_profiles += 1;
        if let Some(unsupported) = all_dimensions
            .iter()
            .find(|dimension| !support.dimensions.contains(dimension))
        {
            let plan = geometry_plan(
                descriptor,
                valid_crs(descriptor),
                *unsupported,
                support.encodings[0],
                support.spatial_semantics[0],
                vec![GeometryType::Point],
            );
            assert_capability(
                descriptor.id(),
                validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                CapabilityReason::CoordinateDimensions,
            );
            dimensions_checked += 1;
        }
        if let Some(unsupported) = all_encodings
            .iter()
            .find(|encoding| !support.encodings.contains(encoding))
        {
            let plan = geometry_plan(
                descriptor,
                valid_crs(descriptor),
                support.dimensions[0],
                *unsupported,
                support.spatial_semantics[0],
                vec![GeometryType::Point],
            );
            assert_capability(
                descriptor.id(),
                validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                CapabilityReason::GeometryEncoding,
            );
            encodings_checked += 1;
        }
        if let Some(unsupported) = all_semantics
            .iter()
            .find(|semantics| !support.spatial_semantics.contains(semantics))
        {
            let plan = geometry_plan(
                descriptor,
                valid_crs(descriptor),
                support.dimensions[0],
                support.encodings[0],
                *unsupported,
                vec![GeometryType::Point],
            );
            assert_capability(
                descriptor.id(),
                validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                CapabilityReason::SpatialSemantics,
            );
            semantics_checked += 1;
        }
        if let Some(unsupported) = ALL_GEOMETRY_TYPES
            .iter()
            .find(|geometry_type| !support.geometry_types.contains(geometry_type))
        {
            let plan = geometry_plan(
                descriptor,
                valid_crs(descriptor),
                support.dimensions[0],
                support.encodings[0],
                support.spatial_semantics[0],
                vec![*unsupported],
            );
            assert_capability(
                descriptor.id(),
                validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                CapabilityReason::GeometryNotSupported,
            );
            types_checked += 1;

            // «Non ho potuto determinare i tipi»: niente tipi **e** nessuna
            // scansione che ne accerti l'assenza. `scansione_completa` va
            // rimesso a `false` a mano perche' il piano di partenza e' valido,
            // e un piano valido ha dichiarato i suoi tipi in modo esatto.
            let mut unresolved = valid_geometry_plan(descriptor);
            let geometry = unresolved.layers[0].contract.geometry.as_mut().unwrap();
            geometry.geometry_types.clear();
            geometry.scansione_completa = false;
            geometry.types_declaration = plenora_io_model::contract::TypesDeclaration::Unresolved;
            aggiorna_schema_del_piano(&mut unresolved);
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &unresolved,
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::GeometryNotSupported,
            );

            // «Ho guardato tutto e geometrie non ce ne sono»: stesso contratto
            // sul filo -- `unresolved`, perche' il vocabolario chiuso non ha un
            // altro valore -- e esito opposto. E' l'unica differenza fra i due
            // piani, quindi e' l'unica cosa che puo' spiegare l'esito diverso.
            let mut accertata = unresolved;
            accertata.layers[0]
                .contract
                .geometry
                .as_mut()
                .unwrap()
                .scansione_completa = true;
            assert!(
                validate_write(
                    descriptor,
                    &accertata,
                    colonne_predefinite(),
                    &senza_opzioni(),
                )
                .is_ok(),
                "{}: un'assenza accertata non ha niente da dichiarare, e \
                 pretendere da lei una dichiarazione preventiva rifiuta una \
                 scrittura che il formato puo' fare",
                descriptor.id()
            );
            unresolved_checked += 1;
        }
        if !support.mixed_types {
            let plan = geometry_plan(
                descriptor,
                valid_crs(descriptor),
                support.dimensions[0],
                support.encodings[0],
                support.spatial_semantics[0],
                vec![GeometryType::Point, GeometryType::LineString],
            );
            assert_capability(
                descriptor.id(),
                validate_write(descriptor, &plan, colonne_predefinite(), &senza_opzioni()),
                CapabilityReason::MixedGeometry,
            );
            mixed_checked += 1;
        }
    }

    assert!(dimensions_checked >= 3);
    assert!(encodings_checked >= 6);
    assert!(semantics_checked >= 8);
    assert_eq!(types_checked, writable_geometry_profiles);
    assert_eq!(unresolved_checked, writable_geometry_profiles);
    assert!(mixed_checked >= 2);
}

#[test]
fn field_type_and_limit_matrix_is_enforced() {
    let mut long_names_checked = 0;
    let mut rejected_types_checked = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        let Some(capabilities) = descriptor.write_capabilities() else {
            continue;
        };

        // Tetto di colonne a zero: il piano ha una colonna, quindi il
        // rifiuto deve arrivare prima di qualunque scrittura.
        assert!(matches!(
            validate_write(
                descriptor,
                &attribute_plan(&["layer"], &Field::new("v", DataType::Utf8, true)),
                0, &senza_opzioni()),
            Err(error) if error.code == plenora_io_model::IoErrorCode::LimitExceeded
        ));

        if let Some(max_bytes) = capabilities.field_names.max_bytes {
            let name = "x".repeat(max_bytes + 1);
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(&["layer"], &Field::new(name, DataType::Utf8, true)),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::FieldNameTooLong,
            );
            long_names_checked += 1;
        }

        if capabilities.type_coercion == TypeCoercionPolicy::Reject
            && !capabilities
                .allowed_types
                .contains(&plenora_io_core::ArrowTypeClass::Nested)
        {
            let nested = DataType::List(Arc::new(Field::new("item", DataType::Int64, true)));
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(&["layer"], &Field::new("nested", nested, true)),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::TypeNotRepresentable,
            );
            rejected_types_checked += 1;
        }

        if matches!(
            capabilities.attributes,
            AttributeWriteSupport::None | AttributeWriteSupport::NamedSubset(_)
        ) {
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(
                        &["layer"],
                        &Field::new("__not_a_native_attribute__", DataType::Utf8, true),
                    ),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::TypeNotRepresentable,
            );
        }

        if capabilities.nullability == NullabilitySupport::NoNulls {
            assert_capability(
                descriptor.id(),
                validate_write(
                    descriptor,
                    &attribute_plan(&["layer"], &Field::new("nullable", DataType::Utf8, true)),
                    colonne_predefinite(),
                    &senza_opzioni(),
                ),
                CapabilityReason::Nullability,
            );
        }
    }
    assert!(long_names_checked >= 1);
    assert!(rejected_types_checked >= 1);
}

/// L'estensione con cui la conformanza scrive ciascun driver.
///
/// Per lo Shapefile e' `shp.d`, cioe' il **directory-dataset**, e non la forma
/// sciolta. Non e' una comodita' per far passare la suite: e' il profilo
/// raccomandato in produzione — un rename solo, crash-atomic — ed e' quello che
/// una suite di conformanza deve esercitare. La forma sciolta ha le proprie
/// prove in `driver-shp`, dove l'opt-in che ora la richiede e' dichiarato per
/// esteso.
fn extension(driver: &str) -> &'static str {
    match driver {
        "geoparquet" => "parquet",
        "geojson" => "geojson",
        "csv" => "csv",
        "gpkg" => "gpkg",
        "shp" => "shp.d",
        "kml" => "kml",
        "xls" => "xlsx",
        "dxf" => "dxf",
        "ipc" => "arrow",
        "filegdb" => "gdb",
        other => panic!("estensione non definita per {other}"),
    }
}

fn output_path(directory: &tempfile::TempDir, driver: &str) -> PathBuf {
    directory
        .path()
        .join(format!("conformance.{}", extension(driver)))
}

fn read_request() -> ReadRequest {
    ReadRequest {
        layer: LayerId(0),
        projected_fields: None,
        projection_mode: ProjectionMode::BestEffort,
        pruning_predicate: None,
        spatial_pruning_hint: None,
        scope: ReadScope::default(),
        batch_target: BatchTarget::default(),
        cancellation: CancellationToken::default(),
    }
}

fn materialize_empty_dataset(driver: &dyn FormatDriver, directory: &tempfile::TempDir) -> PathBuf {
    let descriptor = driver.descriptor();
    let output = output_path(directory, descriptor.id());
    let plan = valid_geometry_plan(descriptor);
    let batch = RecordBatch::new_empty(plan.layers[0].contract.schema.clone());
    let mut writer = driver
        .create(Sink::Path(output.clone()), &plan, &opzioni_scrittura())
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        .unwrap_or_else(|error| panic!("{}: create dataset vuoto: {error}", descriptor.id()));
    writer
        .write(&batch)
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        .unwrap_or_else(|error| panic!("{}: write dataset vuoto: {error}", descriptor.id()));
    writer
        .finish()
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        .unwrap_or_else(|error| panic!("{}: finish dataset vuoto: {error}", descriptor.id()));
    output
}

fn point_wkb(x: f64, y: f64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(21);
    bytes.push(1);
    bytes.extend_from_slice(&1_u32.to_le_bytes());
    bytes.extend_from_slice(&x.to_le_bytes());
    bytes.extend_from_slice(&y.to_le_bytes());
    bytes
}

fn require_ok<T, E: std::fmt::Display>(
    result: Result<T, E>,
    driver_id: &str,
    operation: &str,
) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{driver_id}: {operation}: {error}"),
    }
}

fn materialize_point_dataset(driver: &dyn FormatDriver, directory: &tempfile::TempDir) -> PathBuf {
    let descriptor = driver.descriptor();
    let output = output_path(directory, descriptor.id());
    let plan = valid_geometry_plan(descriptor);
    let geometry = point_wkb(12.5, -7.25);
    let batch = RecordBatch::try_new(
        plan.layers[0].contract.schema.clone(),
        vec![Arc::new(BinaryArray::from(vec![Some(geometry.as_slice())]))],
    )
    .unwrap();
    let mut writer = require_ok(
        driver.create(Sink::Path(output.clone()), &plan, &opzioni_scrittura()),
        descriptor.id(),
        "create determinismo",
    );
    require_ok(writer.write(&batch), descriptor.id(), "write determinismo");
    require_ok(writer.finish(), descriptor.id(), "finish determinismo");
    output
}

fn read_all_batches(
    driver: &dyn FormatDriver,
    source: impl Into<plenora_io_core::Sorgente>,
) -> Vec<RecordBatch> {
    let descriptor = driver.descriptor();
    let mut opts = read_options(descriptor.id());
    let source = source.into().per_lettura(&mut opts);
    let dataset = require_ok(
        driver.open(source, opts),
        descriptor.id(),
        "open determinismo",
    );
    let mut reader = require_ok(
        dataset.open_layer_reader(&read_request()),
        descriptor.id(),
        "reader determinismo",
    );
    let mut batches = Vec::new();
    while let Some(batch) = require_ok(reader.next_batch(), descriptor.id(), "next determinismo") {
        batches.push(batch);
    }
    batches
}

#[test]
fn repeated_local_operations_preserve_semantic_results() {
    let mut checked = Vec::new();
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust || descriptor.write_capabilities().is_none() {
            continue;
        }
        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = materialize_point_dataset(driver.as_ref(), &first_directory);
        let second = materialize_point_dataset(driver.as_ref(), &second_directory);

        assert_eq!(
            read_all_batches(driver.as_ref(), first),
            read_all_batches(driver.as_ref(), second),
            "{}: due esecuzioni equivalenti hanno prodotto risultati semantici diversi",
            descriptor.id()
        );
        checked.push(descriptor.id());
    }
    assert_eq!(
        checked,
        vec![
            "geoparquet",
            "geojson",
            "csv",
            "gpkg",
            "shp",
            "kml",
            "xls",
            "dxf",
            "ipc",
        ]
    );
}

#[test]
fn conditional_writers_report_planned_loss_instead_of_empty_reports() {
    let mut checked = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust
            || descriptor.fidelity_class() != Fidelity::Conditional
            || descriptor.write_capabilities().is_none()
        {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = output_path(&directory, descriptor.id());
        let plan = valid_geometry_plan(descriptor);
        let batch = RecordBatch::new_empty(plan.layers[0].contract.schema.clone());
        let mut writer = driver
            .create(Sink::Path(output), &plan, &opzioni_scrittura())
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: create: {error}", descriptor.id()));

        let preventive = writer.fidelity_assessment().level;
        writer
            .write(&batch)
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: write: {error}", descriptor.id()));
        let published = writer
            .finish()
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: finish: {error}", descriptor.id()));
        assert!(matches!(
            preventive,
            Fidelity::Conditional | Fidelity::Approximating
        ));
        assert_eq!(
            published.fidelity.level,
            if published.loss.is_empty() {
                Fidelity::Conditional
            } else {
                Fidelity::Approximating
            },
            "{}: final assessment follows observed loss",
            descriptor.id()
        );
        checked += 1;
    }
    // 6 dopo il fix #8 della review 2026-08-15: GeoJSON e' passato da
    // `Fidelity::Lossless` a `Fidelity::Conditional`, in linea con il
    // principio scritto in `PRODUCT.md § LossReport ("un report vuoto`
    // significa 'nessuna perdita osservata', non `Lossless`") e con il fatto
    // che il writer non conserva `id`, `bbox` ne' foreign members.
    assert_eq!(checked, 6, "catalogo Conditional pure Rust inatteso");
}

/// Opzioni di lettura sul modello unificato (S4.d).
/// Opzioni di scrittura sul modello unificato.
///
/// `opzioni_scrittura()` non esiste piu' (S4.e): le opzioni portano un
/// `OperationBudget`, che nasce da una costruzione che puo' fallire.
fn opzioni_scrittura() -> WriteOptions {
    match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => WriteOptions::from_write_parts(bundle.into_write_parts()),
        Err(error) => unreachable!("bundle di test non costruibile: {error:?}"),
    }
}

fn opzioni_lettura() -> ReadOptions {
    match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => ReadOptions::from_read_parts(bundle.into_read_parts()),
        Err(error) => unreachable!("bundle non costruibile: {error:?}"),
    }
}

fn read_options(driver: &str) -> ReadOptions {
    let mut options = opzioni_lettura();
    if matches!(driver, "csv" | "dxf" | "xls") {
        options.assume_crs = Some("EPSG:4326".to_owned());
    }
    if matches!(driver, "csv" | "xls") {
        options
            .format_options
            .insert("wkt_column".to_owned(), "geometry".to_owned());
    }
    options
}

#[test]
fn required_projection_is_rejected_at_reader_open_by_non_exact_drivers() {
    let mut checked = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust
            || descriptor.projection_support() != ProjectionSupport::None
        {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = materialize_empty_dataset(driver.as_ref(), &directory);
        let dataset = driver
            .open(Source::Path(output), read_options(descriptor.id()))
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: open dataset vuoto: {error}", descriptor.id()));
        let request = ReadRequest {
            layer: LayerId(0),
            projected_fields: Some(vec![FieldId(0)]),
            projection_mode: ProjectionMode::Required,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        };
        assert!(
            matches!(
                dataset.open_layer_reader(&request),
                Err(error)
                    if error.code == plenora_io_model::IoErrorCode::ProjectionUnsupported
                        && error.driver.as_deref() == Some(descriptor.id())
            ),
            "{}: Required non respinta all'apertura",
            descriptor.id()
        );
        checked += 1;
    }
    assert_eq!(checked, 3, "catalogo non-exact pure Rust inatteso");
}

#[test]
fn every_exact_pure_rust_reader_supports_an_empty_projection() {
    let mut checked = Vec::new();
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust
            || descriptor.projection_support() != ProjectionSupport::Exact
        {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = materialize_point_dataset(driver.as_ref(), &directory);
        let dataset = match driver.open(Source::Path(output), read_options(descriptor.id())) {
            Ok(dataset) => dataset,
            Err(error) => panic!("{}: open projection: {error}", descriptor.id()),
        };
        let mut reader = match dataset.open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: Some(Vec::new()),
            projection_mode: ProjectionMode::Required,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        }) {
            Ok(reader) => reader,
            Err(error) => panic!("{}: projection vuota: {error}", descriptor.id()),
        };
        let batch = match reader.next_batch() {
            Ok(Some(batch)) => batch,
            Ok(None) => panic!("{}: projection ha perso la riga", descriptor.id()),
            Err(error) => panic!("{}: next projection: {error}", descriptor.id()),
        };
        assert_eq!(batch.num_rows(), 1, "{}", descriptor.id());
        assert_eq!(batch.num_columns(), 0, "{}", descriptor.id());
        checked.push(descriptor.id());
    }
    checked.sort_unstable();
    assert_eq!(
        checked,
        vec!["csv", "geojson", "geoparquet", "gpkg", "ipc", "shp"]
    );
}

#[test]
fn single_active_reader_is_enforced_by_every_pure_rust_descriptor() {
    let mut checked = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust
            || descriptor.reader_concurrency() != ReaderConcurrency::SingleActiveReader
        {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = materialize_empty_dataset(driver.as_ref(), &directory);
        let dataset = driver
            .open(Source::Path(output), read_options(descriptor.id()))
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: open dataset vuoto: {error}", descriptor.id()));
        let first = dataset
            .open_layer_reader(&read_request())
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: primo reader: {error}", descriptor.id()));
        assert!(
            matches!(
                dataset.open_layer_reader(&read_request()),
                Err(error)
                    if error.code == plenora_io_model::IoErrorCode::ReaderBusy
                        && error.driver.as_deref() == Some(descriptor.id())
            ),
            "{}: secondo reader concorrente non respinto",
            descriptor.id()
        );
        drop(first);
        dataset
            .open_layer_reader(&read_request())
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: reader dopo drop: {error}", descriptor.id()));
        checked += 1;
    }
    assert_eq!(checked, 3, "catalogo SingleActiveReader inatteso");
}

#[test]
fn independent_reader_descriptor_allows_two_live_readers() {
    let driver = driver_ipc::IpcDriver;
    assert_eq!(
        driver.descriptor().reader_concurrency(),
        ReaderConcurrency::MultipleIndependentReaders
    );
    let directory = tempfile::tempdir().unwrap();
    let output = materialize_empty_dataset(&driver, &directory);
    let dataset = driver
        .open(Source::Path(output), opzioni_lettura())
        .unwrap();

    let first = dataset.open_layer_reader(&read_request()).unwrap();
    let second = dataset.open_layer_reader(&read_request()).unwrap();
    drop((first, second));
}

#[test]
fn create_is_no_clobber_for_every_pure_rust_writer() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust || descriptor.write_capabilities().is_none() {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = output_path(&directory, descriptor.id());
        std::fs::write(&output, b"existing").unwrap();
        let result = driver.create(
            Sink::Path(output.clone()),
            &valid_geometry_plan(descriptor),
            &opzioni_scrittura(),
        );
        assert!(
            matches!(
                result,
                Err(error) if error.code == plenora_io_model::IoErrorCode::OutputExists
            ),
            "{}: create non ha rispettato no-clobber",
            descriptor.id()
        );
        assert_eq!(
            std::fs::read(&output).unwrap(),
            b"existing",
            "{}: create ha modificato un output preesistente",
            descriptor.id()
        );
    }
}

#[test]
fn dropping_writer_never_publishes_partial_output() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.runtime() != Runtime::PureRust || descriptor.write_capabilities().is_none() {
            continue;
        }
        let directory = tempfile::tempdir().unwrap();
        let output = output_path(&directory, descriptor.id());
        let writer = driver
            .create(
                Sink::Path(output.clone()),
                &valid_geometry_plan(descriptor),
                &opzioni_scrittura(),
            )
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: create valido: {error}", descriptor.id()));
        drop(writer);
        assert!(
            !output.exists(),
            "{}: output pubblicato senza finish",
            descriptor.id()
        );
        let residuals = std::fs::read_dir(directory.path())
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(
            residuals.is_empty(),
            "{}: drop ha lasciato {} residui temporanei",
            descriptor.id(),
            residuals.len()
        );
    }
}

// ---------------------------------------------------------------------------
// L0.7 / S6 — lo schema dichiarativo delle `format_options`
// ---------------------------------------------------------------------------

use plenora_io_model::format_options::{FaseOpzione, ValoreAmmesso};

/// Il registro delle opzioni, composto in core dall'elenco dei driver.
fn registro_opzioni() -> plenora_io_core::DriverRegistry {
    let mut registry = plenora_io_core::DriverRegistry::new();
    for driver in drivers() {
        registry.register(driver);
    }
    registry
}

/// La destinazione che un valore enumerato pretende, quando la pretende.
///
/// `publish_mode` e' l'unico caso oggi: il suo valore deve concordare con il
/// suffisso del sink, un vincolo che lega due cose — opzione e destinazione —
/// e che nessuna grammatica su un singolo valore puo' esprimere. La tabella
/// sta qui, esplicita, invece di far saltare il caso al test: se domani
/// un'altra opzione avesse lo stesso accoppiamento, si aggiunge una riga e
/// resta visibile che l'accoppiamento esiste.
fn destinazione_richiesta(chiave: &str, valore: &str) -> Option<&'static str> {
    match (chiave, valore) {
        ("publish_mode", "shapefile_directory_dataset") => Some("shp.d"),
        ("publish_mode", "loose_shapefile_set") => Some("shp"),
        _ => None,
    }
}

fn opzioni_scrittura_con(chiave: &str, valore: &str) -> WriteOptions {
    let mut opts = opzioni_scrittura();
    opts.format_options
        .insert(chiave.to_owned(), valore.to_owned());
    opts
}

/// Scrive un dataset minimo e restituisce l'esito, senza `unwrap`.
fn scrive_con(
    driver: &dyn FormatDriver,
    destinazione: PathBuf,
    opts: &WriteOptions,
) -> plenora_io_model::Result<()> {
    let descriptor = driver.descriptor();
    let plan = valid_geometry_plan(descriptor);
    let batch = RecordBatch::new_empty(plan.layers[0].contract.schema.clone());
    let mut writer = driver.create(Sink::Path(destinazione), &plan, opts)?;
    writer.write(&batch)?;
    writer.finish()?;
    Ok(())
}

#[test]
fn every_driver_has_a_schema_for_options() {
    let registro = registro_opzioni();
    let schemi = registro.format_options();
    let attesi: Vec<&str> = drivers()
        .iter()
        .map(|driver| driver.descriptor().id())
        .collect();

    assert_eq!(
        schemi.len(),
        attesi.len(),
        "il registro non copre l'elenco dei driver"
    );
    for id in &attesi {
        assert!(
            schemi.iter().any(|(registrato, _)| registrato == id),
            "{id}: assente dal registro delle format_options"
        );
    }

    // Il registro e' derivato, quindi la copertura e' garantita dal tipo: qui
    // si sorveglia che resti derivato. Cio' che invece un tipo non garantisce
    // e' che le chiavi siano sensate — nessun duplicato, nessuna vuota — e che
    // un default dichiarato sia esso stesso valido secondo la propria forma.
    for (id, schema) in schemi {
        let mut viste = std::collections::BTreeSet::new();
        for opzione in schema.opzioni {
            assert!(!opzione.chiave.is_empty(), "{id}: opzione con chiave vuota");
            assert!(
                viste.insert(opzione.chiave),
                "{id}: chiave '{}' dichiarata due volte",
                opzione.chiave
            );
            assert!(
                !opzione.descrizione.is_empty(),
                "{id}: '{}' senza descrizione",
                opzione.chiave
            );
            if let Some(predefinito) = opzione.predefinito {
                assert!(
                    opzione.valore.verifica(predefinito).is_ok(),
                    "{id}: il default '{predefinito}' di '{}' non rispetta la propria forma",
                    opzione.chiave
                );
            }
        }
    }
}

#[test]
fn unknown_option_key_produces_typed_error_not_silent_ignore() {
    for driver in drivers() {
        let descriptor = driver.descriptor();
        // Senza il tier GDB, FileGDB rifiuta per driver indisponibile prima di
        // guardare le opzioni. Non e' un'ignoranza silenziosa — e' un rifiuto
        // che precede — e pretendere qui la categoria dello schema misurerebbe
        // l'ordine dei controlli invece del controllo. Con la feature attiva
        // (gate «test FileGDB feature-on») il driver rientra nel giro.
        if descriptor.id() == "filegdb" && !cfg!(feature = "gdal-backend") {
            continue;
        }
        let mut opts = read_options(descriptor.id());
        opts.format_options
            .insert("optzione_inesistente".to_owned(), "x".to_owned());

        let esito = driver.open(Source::Path(structural_fixture(descriptor.id())), opts);
        let Err(errore) = esito else {
            panic!(
                "{}: una chiave sconosciuta e' stata ignorata",
                descriptor.id()
            )
        };
        assert_eq!(
            errore.category,
            plenora_io_model::ErrorCategory::InvalidConfiguration,
            "{}: categoria sbagliata per una chiave sconosciuta ({errore})",
            descriptor.id()
        );
        let testo = errore.to_string();
        assert!(
            !testo.contains("optzione_inesistente"),
            "{}: l'errore espone la chiave rifiutata: {errore}",
            descriptor.id()
        );
        // L'errore deve elencare cosa si accetta, non solo cosa si rifiuta:
        // altrimenti chi ha sbagliato a scrivere non sa dove guardare.
        let attese = descriptor.format_options().chiavi(FaseOpzione::Lettura);
        if attese.is_empty() {
            assert!(
                testo.contains("opzione sconosciuta"),
                "{}: schema vuoto, ma l'errore non lo dice: {errore}",
                descriptor.id()
            );
        } else {
            for chiave in attese {
                assert!(
                    testo.contains(chiave),
                    "{}: l'errore non elenca '{chiave}': {errore}",
                    descriptor.id()
                );
            }
        }
    }
}

#[test]
fn unknown_compression_value_produces_typed_error_not_snappy_default() {
    let directory = tempfile::tempdir().unwrap();
    let driver = driver_geoparquet::GeoParquetDriver;

    // Il caso peggiore del censimento: `zstsd` e' un refuso di `zstd`, e prima
    // produceva un file valido compresso con snappy — nessun errore, nessun
    // avviso, e la compressione richiesta semplicemente non applicata.
    let destinazione = directory.path().join("refuso.parquet");
    let esito = scrive_con(
        &driver,
        destinazione.clone(),
        &opzioni_scrittura_con("compression", "zstsd"),
    );
    let Err(errore) = esito else {
        panic!("un valore di compressione ignoto e' degradato a snappy in silenzio")
    };
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::InvalidConfiguration,
        "categoria sbagliata: {errore}"
    );
    let testo = errore.to_string();
    assert!(
        !testo.contains("zstsd"),
        "l'errore espone il valore rifiutato: {errore}"
    );
    assert!(
        testo.contains("zstd"),
        "l'errore non elenca i valori ammessi: {errore}"
    );

    // E il file non deve esistere: un errore che lascia un artefatto parziale
    // sposta il problema piu' avanti invece di fermarlo.
    assert!(
        !destinazione.exists(),
        "il rifiuto ha lasciato un file al suo posto"
    );
}

#[test]
fn una_chiave_di_scrittura_passata_in_lettura_e_rifiutata() {
    let mut provati = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        for opzione in descriptor.format_options().opzioni {
            if opzione.fase != FaseOpzione::Scrittura {
                continue;
            }
            provati += 1;
            let mut opts = read_options(descriptor.id());
            let valore = match opzione.valore {
                ValoreAmmesso::Enumerato(ammessi) => {
                    (*ammessi.first().expect("enumerazione senza valori")).to_owned()
                }
                ValoreAmmesso::RealePositivo => "1.0".to_owned(),
                ValoreAmmesso::Booleano => "true".to_owned(),
                ValoreAmmesso::Carattere => ";".to_owned(),
                ValoreAmmesso::Intero { minimo, .. } => minimo.to_string(),
                ValoreAmmesso::Testo => "x".to_owned(),
            };
            opts.format_options
                .insert(opzione.chiave.to_owned(), valore);

            let esito = driver.open(Source::Path(structural_fixture(descriptor.id())), opts);
            let Err(errore) = esito else {
                panic!(
                    "{}: '{}' vale in scrittura ma la lettura l'ha accettata",
                    descriptor.id(),
                    opzione.chiave
                )
            };
            assert_eq!(
                errore.category,
                plenora_io_model::ErrorCategory::InvalidConfiguration,
                "{}: '{}' rifiutata con la categoria sbagliata: {errore}",
                descriptor.id(),
                opzione.chiave
            );
            // L'errore deve dire *perche'*: la fase, non un generico rifiuto.
            assert!(
                errore.to_string().contains("scrittura"),
                "{}: '{}' rifiutata senza nominare la fase: {errore}",
                descriptor.id(),
                opzione.chiave
            );
        }
    }
    assert!(
        provati > 0,
        "nessuna opzione di sola scrittura: il test non ha verificato niente"
    );
}

#[test]
fn ogni_valore_ammesso_dallo_schema_e_accettato_dal_driver() {
    // Copre le enumerazioni di **scrittura** con una scrittura vera: e' li'
    // che lo schema puo' promettere piu' di quanto il driver mantenga, perche'
    // il driver traduce il valore in una scelta (un codec, un encoding, una
    // forma di pubblicazione) e la traduzione puo' non avere il caso.
    //
    // Le enumerazioni di **lettura** — oggi solo `row_diagnostics.key_policy`
    // — pretendono un dataset con una chiave gia' presente, cioe' un fixture
    // che vive nel driver: `emit` e `redact` sono esercitate entrambe dai test
    // di `driver-shp`. Questo test non le duplica e non finge di coprirle.
    let directory = tempfile::tempdir().unwrap();
    let mut provati = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.write_capabilities().is_none() {
            continue;
        }
        for opzione in descriptor.format_options().opzioni {
            let ValoreAmmesso::Enumerato(ammessi) = opzione.valore else {
                continue;
            };
            if !opzione.fase.copre(FaseOpzione::Scrittura) {
                continue;
            }
            for valore in ammessi {
                provati += 1;
                let suffisso = destinazione_richiesta(opzione.chiave, valore)
                    // Motivo fallback: Opzione senza suffisso specifico: usa l estensione del driver in prova.
                    .unwrap_or_else(|| extension(descriptor.id()));
                let destinazione = directory.path().join(format!(
                    "{}-{}-{valore}.{suffisso}",
                    descriptor.id(),
                    opzione.chiave
                ));
                if let Err(errore) = scrive_con(
                    &*driver,
                    destinazione,
                    &opzioni_scrittura_con(opzione.chiave, valore),
                ) {
                    panic!(
                        "{}: lo schema promette '{valore}' per '{}', il driver lo rifiuta: {errore}",
                        descriptor.id(), opzione.chiave
                    );
                }
            }
        }
    }
    assert!(
        provati > 0,
        "nessun valore enumerato di scrittura: il test non ha verificato niente"
    );
}

/// Il contratto del primo layer, riletto dal file appena scritto.
///
/// E' la forma di uguaglianza che `DeterminismLevel::Semantic` promette: due
/// scritture della stessa cosa possono differire nei byte, non in cio' che si
/// rilegge.
fn contratto_riletto(driver: &dyn FormatDriver, path: &std::path::Path) -> String {
    let dataset = driver
        .open(
            Source::Path(path.to_path_buf()),
            read_options(driver.descriptor().id()),
        )
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        .unwrap_or_else(|error| panic!("rilettura di {}: {error}", path.display()));
    let layer = &dataset.layers()[0];
    let campi: Vec<String> = layer
        .contract
        .schema
        .fields()
        .iter()
        .map(|campo| {
            format!(
                "{}:{:?}:{}",
                campo.name(),
                campo.data_type(),
                campo.is_nullable()
            )
        })
        .collect();
    let geometria = layer.contract.geometry.as_ref().map(|g| {
        format!(
            "{}/{:?}/{:?}/{:?}",
            g.name, g.encoding, g.dimensions, g.spatial_semantics
        )
    });
    format!("{campi:?}|{geometria:?}")
}

#[test]
fn il_default_dichiarato_e_quello_applicato() {
    // Un default dichiarato che il driver non applica e' peggio di un default
    // non dichiarato: promette un comportamento e ne produce un altro.
    //
    // La prima stesura confrontava i **byte** dei due file. Era sbagliato per
    // contratto: tutti e dieci i driver dichiarano
    // `write_determinism: Semantic`, non `ByteForByte`, quindi nessuno promette
    // che due scritture della stessa cosa diano gli stessi byte. Passava per
    // fortuna — finche' due scritture XLSX non sono cadute a cavallo di un
    // secondo, e i timestamp dentro il contenitore ZIP le hanno rese diverse.
    // Un test che pretende una garanzia che nessuno ha fatto non e' severo:
    // e' rumoroso, e prima o poi viene messo a tacere.
    //
    // Il confronto e' ora sul **contratto riletto**: si riaprono i due file e
    // si confrontano schema e geometria del layer. E' cio' che il livello
    // `Semantic` promette, ed e' discriminante per le opzioni che governano la
    // forma dell'uscita — `geometry_encoding` fra `wkt` e `xy` cambia le
    // colonne, `delimiter` cambia come si rileggono.
    //
    // Cosa **non** copre: un'opzione che governi una proprieta' invisibile al
    // contratto. Oggi e' `compression` di GeoParquet, coperta a parte dai test
    // del driver, che leggono il codec dal footer. Detto qui perche' un test
    // trasversale che tace su cio' che non vede e' peggio di uno che lo dice.
    let directory = tempfile::tempdir().unwrap();
    let mut provati = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.write_capabilities().is_none() {
            continue;
        }
        for opzione in descriptor.format_options().opzioni {
            let Some(predefinito) = opzione.predefinito else {
                continue;
            };
            if !opzione.fase.copre(FaseOpzione::Scrittura) {
                continue;
            }
            provati += 1;
            let estensione = extension(descriptor.id());
            let omesso = directory.path().join(format!(
                "{}-{}-omesso.{estensione}",
                descriptor.id(),
                opzione.chiave
            ));
            let esplicito = directory.path().join(format!(
                "{}-{}-esplicito.{estensione}",
                descriptor.id(),
                opzione.chiave
            ));

            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            scrive_con(&*driver, omesso.clone(), &opzioni_scrittura()).unwrap_or_else(|error| {
                panic!(
                    "{}: scrittura senza '{}': {error}",
                    descriptor.id(),
                    opzione.chiave
                )
            });
            scrive_con(
                &*driver,
                esplicito.clone(),
                &opzioni_scrittura_con(opzione.chiave, predefinito),
            )
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| {
                panic!(
                    "{}: scrittura con '{}' = '{predefinito}': {error}",
                    descriptor.id(),
                    opzione.chiave
                )
            });

            assert_eq!(
                contratto_riletto(&*driver, &omesso),
                contratto_riletto(&*driver, &esplicito),
                "{}: omettere '{}' non equivale a dichiararlo '{predefinito}'",
                descriptor.id(),
                opzione.chiave
            );
        }
    }
    assert!(
        provati > 0,
        "nessun default di scrittura dichiarato: il test non ha verificato niente"
    );
}

fn structural_fixture(id: &str) -> std::path::PathBuf {
    let name = match id {
        "csv" => "canonico.csv",
        "shp" => "canonico_punti.shp",
        "gpkg" => "canonico.gpkg",
        "filegdb" => "canonico.gdb",
        "geojson" => "canonico.geojson",
        "kml" => "canonico.kml",
        "dxf" => "canonico.dxf",
        "geoparquet" => "canonico.parquet",
        "ipc" => "canonico.arrow",
        "xls" => "canonico.xlsx",
        _ => panic!("driver non enumerato"),
    };
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/canoniche")
        .join(name)
}

/// Every declared option enters this matrix automatically, in both directions.
#[test]
fn catalog_options_reject_invalid_configuration_in_every_direction() {
    let directory = tempfile::tempdir().unwrap();
    let catalog = crate::cmd_catalog();
    assert_eq!(
        catalog["drivers"].as_array().unwrap().len(),
        drivers().len()
    );
    let mut cases = 0;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        for phase in [FaseOpzione::Lettura, FaseOpzione::Scrittura] {
            let check = |key: &str, value: &str| {
                let result = if phase == FaseOpzione::Lettura {
                    let mut opts = read_options(descriptor.id());
                    if matches!(key, "x_column" | "y_column") {
                        opts.format_options.remove("wkt_column");
                        opts.format_options.insert(
                            if key == "x_column" {
                                "y_column"
                            } else {
                                "x_column"
                            }
                            .to_owned(),
                            "geometry".to_owned(),
                        );
                    }
                    opts.format_options.insert(key.to_owned(), value.to_owned());
                    driver
                        .open(Source::Path(structural_fixture(descriptor.id())), opts)
                        .and_then(|dataset| {
                            for layer in dataset.layers() {
                                if let Some(error) = dataset.rifiuto_del_layer(layer.id) {
                                    return Err(error);
                                }
                            }
                            Ok(())
                        })
                } else {
                    driver
                        .create(
                            Sink::Path(
                                directory
                                    .path()
                                    .join(format!("out.{}", extension(descriptor.id()))),
                            ),
                            &valid_geometry_plan(driver_gpkg::GpkgDriver.descriptor()),
                            &opzioni_scrittura_con(key, value),
                        )
                        .map(|_| ())
                };
                let error =
                    result.expect_err(&format!("{} {phase:?} {key}={value}", descriptor.id()));
                assert_option_error(descriptor.id(), phase, key, value, &error);
            };
            check("SECRET_UNKNOWN_OPTION", "SECRET_UNKNOWN_VALUE");
            for option in descriptor.format_options().opzioni {
                // Empty is outside every declared domain, including free text.
                check(option.chiave, "");
                cases += 1;
                if option.fase.copre(phase) {
                    match option.valore {
                        ValoreAmmesso::Intero { minimo, massimo } => {
                            check(option.chiave, "SECRET_UNKNOWN_VALUE");
                            if minimo > 0 {
                                check(option.chiave, &(minimo - 1).to_string());
                            }
                            check(
                                option.chiave,
                                &u128::from(massimo).saturating_add(1).to_string(),
                            );
                        }
                        // All current text options name existing columns or objects.
                        // A new text option must satisfy the same reference contract.
                        ValoreAmmesso::Testo
                        | ValoreAmmesso::Enumerato(_)
                        | ValoreAmmesso::Carattere
                        | ValoreAmmesso::RealePositivo
                        | ValoreAmmesso::Booleano => {
                            check(option.chiave, "SECRET_MISSING_OBJECT");
                        }
                    }
                } else {
                    let value = match option.valore {
                        ValoreAmmesso::Enumerato(values) => values[0].to_owned(),
                        ValoreAmmesso::Intero { minimo, .. } => minimo.to_string(),
                        ValoreAmmesso::Carattere => ",".to_owned(),
                        ValoreAmmesso::RealePositivo => "1.0".to_owned(),
                        ValoreAmmesso::Booleano => "true".to_owned(),
                        ValoreAmmesso::Testo => "SECRET_MISSING_OBJECT".to_owned(),
                    };
                    check(option.chiave, &value);
                }
            }
        }
    }
    assert!(cases > 0);
}

fn assert_option_error(
    driver: &str,
    phase: FaseOpzione,
    key: &str,
    value: &str,
    error: &plenora_io_model::PlenoraIoError,
) {
    if driver == "filegdb" && phase == FaseOpzione::Lettura && !cfg!(feature = "gdal-backend") {
        // Lo stub rifiuta il tier prima di struttura e opzioni.
        assert_eq!(error.category, plenora_io_model::ErrorCategory::Unsupported);
        assert_eq!(error.code, plenora_io_model::IoErrorCode::Unsupported);
        assert!(error.message.contains("gdal-backend"));
        return;
    }
    let rule = plenora_io_model::error_table::Situation::InvalidConfiguration.rule();
    assert_eq!(
        (error.category, error.phase, error.code),
        (rule.category, rule.phase, rule.code),
        "{driver} {phase:?} {key}={value}: {error}",
    );
}

#[test]
fn missing_layer_uses_the_table_for_every_available_driver() {
    use plenora_io_model::error_table::Situation;
    for driver in drivers() {
        let descriptor = driver.descriptor();
        if descriptor.id() == "filegdb" && !cfg!(feature = "gdal-backend") {
            continue; // The feature-on invocation covers the native constructor.
        }
        let mut opts = read_options(descriptor.id());
        if descriptor.id() == "shp" {
            opts.assume_crs = Some("EPSG:3003".to_owned());
        }
        let dataset = driver
            .open(Source::Path(structural_fixture(descriptor.id())), opts)
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: {error}", descriptor.id()));
        let request = ReadRequest {
            layer: LayerId(u32::MAX),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::Complete,
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::new(),
        };
        let Err(error) = dataset.open_layer_reader(&request) else {
            panic!("{} accepted missing layer", descriptor.id());
        };
        let rule = Situation::MissingLayer.rule();
        assert_eq!(
            (error.category, error.phase, error.code),
            (rule.category, rule.phase, rule.code),
            "{}: {error}",
            descriptor.id()
        );
        assert!(!error.message.is_empty());
    }
}

#[test]
fn limit_one_reaches_every_catalog_decoder() {
    for driver in drivers() {
        let id = driver.descriptor().id();
        if id == "filegdb" && !cfg!(feature = "gdal-backend") {
            continue;
        }
        let mut args = vec![
            "read".to_owned(),
            structural_fixture(id).to_string_lossy().into_owned(),
            "--layer".to_owned(),
            "0".to_owned(),
            "--limit".to_owned(),
            "1".to_owned(),
        ];
        if id == "shp" {
            args.extend(["--assume-crs".to_owned(), "EPSG:3003".to_owned()]);
        }
        if matches!(id, "csv" | "xls" | "dxf") {
            args.extend(["--assume-crs".to_owned(), "EPSG:4326".to_owned()]);
        }
        if matches!(id, "csv" | "xls") {
            args.extend(["--opt".to_owned(), "wkt_column=geometry".to_owned()]);
        }
        let (_, result) = crate::esegui(&args, &CancellationToken::new());
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        let doc = result.unwrap_or_else(|error| panic!("{id}: {error:?}"));
        assert_eq!(doc["rows_read"], 1, "{id}: {doc}");
        assert_eq!(doc["truncated"], true, "{id}: {doc}");
    }
}

#[test]
fn missing_layer_matrix_covers_commands_and_writers() {
    use plenora_io_model::error_table::Situation;
    let root = tempfile::tempdir().unwrap();
    for driver in drivers() {
        let id = driver.descriptor().id();
        if id == "filegdb" && !cfg!(feature = "gdal-backend") {
            continue;
        }
        for command in ["read", "convert", "write", "inspect", "layers"] {
            let mut args = vec![
                command.to_owned(),
                structural_fixture(id).to_string_lossy().into_owned(),
            ];
            if matches!(command, "convert" | "write") {
                args.push(
                    root.path()
                        .join(format!("{id}-{command}.arrow"))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            if command == "convert" {
                args.extend([
                    "--from".to_owned(),
                    id.to_owned(),
                    "--to".to_owned(),
                    "ipc".to_owned(),
                ]);
            }
            if command == "write" {
                args[1] = structural_fixture("ipc").to_string_lossy().into_owned();
                args.extend(["--to".to_owned(), id.to_owned()]);
            }
            if id == "shp" && matches!(command, "read" | "convert") {
                args.extend(["--assume-crs".to_owned(), "EPSG:3003".to_owned()]);
            }
            args.extend(["--layer".to_owned(), u32::MAX.to_string()]);
            if matches!(id, "csv" | "xls" | "dxf") && matches!(command, "read" | "convert") {
                args.extend(["--assume-crs".to_owned(), "EPSG:4326".to_owned()]);
            }
            if matches!(id, "csv" | "xls") && matches!(command, "read" | "convert") {
                args.extend(["--in-opt".to_owned(), "wkt_column=geometry".to_owned()]);
            }
            let (_, result) = crate::esegui(&args, &CancellationToken::new());
            let (_, doc) = result.expect_err(&format!("{id} {command}"));
            // inspect/layers enumerate the catalog and have no layer selector.
            let rule = if matches!(command, "inspect" | "layers") {
                Situation::InvalidConfiguration
            } else {
                Situation::MissingLayer
            }
            .rule();
            assert_eq!(
                doc["error"]["category"],
                serde_json::to_value(rule.category).unwrap(),
                "{id} {command}: {doc}"
            );
            assert_eq!(
                doc["error"]["phase"],
                serde_json::to_value(rule.phase).unwrap(),
                "{id} {command}: {doc}"
            );
            assert_eq!(
                doc["error"]["code"], rule.wire_code,
                "{id} {command}: {doc}"
            );
        }
        let plan = valid_geometry_plan(driver.descriptor());
        let mut writer = driver
            .create(
                Sink::Path(root.path().join(format!("writer-{}.{}", id, extension(id)))),
                &plan,
                &opzioni_scrittura(),
            )
            .unwrap();
        let batch = RecordBatch::new_empty(plan.layers[0].contract.schema.clone());
        let error = writer
            .write_to_layer(LayerId(u32::MAX), &batch)
            .unwrap_err();
        let rule = Situation::MissingLayer.rule();
        assert_eq!(
            (error.category, error.phase, error.code),
            (rule.category, rule.phase, rule.code),
            "{id}: {error}"
        );
    }
}

#[test]
fn large_and_view_write_rejections_use_base_classes_for_every_driver() {
    use arrow_array::{new_empty_array, ArrayRef};
    use plenora_io_model::error_table::Situation;
    let item = Arc::new(Field::new("item", DataType::Int32, true));
    let variants = [
        (DataType::LargeUtf8, "utf8"),
        (DataType::Utf8View, "utf8"),
        (DataType::LargeBinary, "binary"),
        (DataType::BinaryView, "binary"),
        (DataType::LargeList(item.clone()), "nested"),
        (DataType::ListView(item.clone()), "nested"),
        (DataType::LargeListView(item), "nested"),
    ];
    let root = tempfile::tempdir().unwrap();
    for driver in drivers() {
        let id = driver.descriptor().id();
        if id == "filegdb" && !cfg!(feature = "gdal-backend") {
            continue;
        }
        for (index, (data_type, class)) in variants.iter().enumerate() {
            let mut plan = valid_geometry_plan(driver.descriptor());
            let contract = &mut plan.layers[0].contract;
            let mut fields = contract
                .schema
                .fields()
                .iter()
                .map(|f| f.as_ref().clone())
                .collect::<Vec<_>>();
            fields.push(Field::new("value", data_type.clone(), true));
            contract.schema = Arc::new(Schema::new_with_metadata(
                fields,
                contract.schema.metadata().clone(),
            ));
            let columns: Vec<ArrayRef> = contract
                .schema
                .fields()
                .iter()
                .map(|f| new_empty_array(f.data_type()))
                .collect();
            let batch = RecordBatch::try_new(contract.schema.clone(), columns).unwrap();
            let result = driver
                .create(
                    Sink::Path(root.path().join(format!("{id}-{index}.{}", extension(id)))),
                    &plan,
                    &opzioni_scrittura(),
                )
                .and_then(|mut writer| {
                    writer.write(&batch)?;
                    writer.finish().map(|_| ())
                });
            if let Err(error) = result {
                let rule = Situation::UnrepresentableWriteType.rule();
                assert_eq!(
                    (error.category, error.phase, error.code),
                    (rule.category, rule.phase, rule.code),
                    "{id} {data_type}: {error}"
                );
                assert!(error.message.contains(class), "{id} {data_type}: {error}");
                assert!(!error.message.contains("large_utf8"));
            }
        }
    }
}

#[test]
fn limit_stops_before_malformed_text_and_xml_tails() {
    use std::io::{Read, Write};
    let root = tempfile::tempdir().unwrap();
    let cases = [
        ("csv", "geometry\nPOINT (0 0)\n\"unterminated"),
        (
            "geojson",
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[0,0]},"properties":{}},BROKEN"#,
        ),
        (
            "kml",
            r#"<kml xmlns="http://www.opengis.net/kml/2.2"><Document><Placemark><Point><coordinates>0,0</coordinates></Point></Placemark><BROKEN"#,
        ),
        (
            "dxf",
            "0\nSECTION\n2\nENTITIES\n0\nPOINT\n8\n0\n10\n0\n20\n0\n0\nPOINT\n10\nBROKEN\n",
        ),
    ];
    for (id, content) in cases {
        let path = root.path().join(format!("tail.{}", extension(id)));
        std::fs::write(&path, content).unwrap();
        let mut args = vec![
            "read".to_owned(),
            path.to_string_lossy().into_owned(),
            "--layer".to_owned(),
            "0".to_owned(),
        ];
        if matches!(id, "csv" | "dxf") {
            args.extend(["--assume-crs".to_owned(), "EPSG:4326".to_owned()]);
        }
        if id == "csv" {
            args.extend(["--opt".to_owned(), "wkt_column=geometry".to_owned()]);
        }
        let (_, full) = crate::esegui(&args, &CancellationToken::new());
        assert!(
            full.is_err(),
            "{id} must detect the bad tail in a complete read"
        );
        args.extend(["--limit".to_owned(), "1".to_owned()]);
        let (_, result) = crate::esegui(&args, &CancellationToken::new());
        // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
        let doc = result.unwrap_or_else(|error| panic!("{id}: {error:?}"));
        assert_eq!(doc["rows_read"], 1, "{id}: {doc}");
        assert_eq!(doc["truncated"], true);
    }
    let mut archive =
        zip::ZipArchive::new(std::fs::File::open(structural_fixture("xls")).unwrap()).unwrap();
    let path = root.path().join("tail.xlsx");
    let mut output = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for index in 0..archive.len() {
        let mut member = archive.by_index(index).unwrap();
        let name = member.name().unwrap().to_string();
        if name != "xl/worksheets/sheet1.xml" {
            output.raw_copy_file(member).unwrap();
            continue;
        }
        let mut xml = String::new();
        member.read_to_string(&mut xml).unwrap();
        let stop = xml.match_indices("</row>").nth(1).unwrap().0 + "</row>".len();
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&xml.as_bytes()[..stop]).unwrap();
        output
            .write_all(b"<row r=\"999999999999999999999999999\"><BROKEN")
            .unwrap();
    }
    output.finish().unwrap();
    let mut args = vec![
        "read".to_owned(),
        path.to_string_lossy().into_owned(),
        "--assume-crs".to_owned(),
        "EPSG:4326".to_owned(),
        "--opt".to_owned(),
        "wkt_column=geometry".to_owned(),
    ];
    assert!(crate::esegui(&args, &CancellationToken::new()).1.is_err());
    args.extend(["--limit".to_owned(), "1".to_owned()]);
    let doc = crate::esegui(&args, &CancellationToken::new()).1.unwrap();
    assert_eq!(doc["rows_read"], 1);
    assert_eq!(doc["truncated"], true);
}

#[test]
#[allow(clippy::too_many_lines)] // Audit del confine comune e di tutti i driver.
fn internal_layer_constructors_reference_the_unique_missing_layer_situation() {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Audit {
        constructors: usize,
        has_situation: bool,
    }
    impl<'ast> Visit<'ast> for Audit {
        fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
            assert_ne!(
                node.sig.ident, "open_layer_reader",
                "drivers must use the verified boundary"
            );
            if node.sig.ident == "open_verified_reader" {
                self.constructors += 1;
            }
            if node.sig.ident == "write_to_layer" {
                self.has_situation = false;
                syn::visit::visit_block(self, &node.block);
                assert!(
                    self.has_situation,
                    "internal constructor {} bypasses MissingLayer",
                    node.sig.ident
                );
                self.constructors += 1;
            }
        }
        fn visit_path(&mut self, path: &'ast syn::Path) {
            self.has_situation |= path
                .segments
                .iter()
                .any(|part| part.ident == "MissingLayer");
            syn::visit::visit_path(self, path);
        }
    }
    struct Calls(Vec<String>);
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
            if let syn::Expr::Path(p) = node.func.as_ref() {
                self.0
                    .push(p.path.segments.last().unwrap().ident.to_string());
            }
            syn::visit::visit_expr_call(self, node);
        }
        fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
            self.0.push(node.method.to_string());
            syn::visit::visit_expr_method_call(self, node);
        }
    }
    let core = syn::parse_file(include_str!("../../plenora-io-core/src/driver.rs")).unwrap();
    let boundary = core
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Trait(t) if t.ident == "OpenDatasetHandle" => {
                t.items.iter().find_map(|item| match item {
                    syn::TraitItem::Fn(f) if f.sig.ident == "open_layer_reader" => {
                        f.default.as_ref()
                    }
                    _ => None,
                })
            }
            _ => None,
        })
        .unwrap();
    let mut calls = Calls(Vec::new());
    calls.visit_block(boundary);
    assert!(
        calls.0.iter().position(|n| n == "verify_layer").unwrap()
            < calls
                .0
                .iter()
                .position(|n| n == "open_verified_reader")
                .unwrap()
    );
    let adapters = syn::parse_file(include_str!(
        "../../plenora-io-core/src/driver/reader_adapters.rs"
    ))
    .unwrap();
    let mut guard = Audit::default();
    let mut preparation_called = false;
    for item in &adapters.items {
        if let syn::Item::Fn(f) = item {
            if f.sig.ident == "prepare_layer_index" {
                guard.visit_block(&f.block);
            }
            if f.sig.ident == "verify_layer" {
                let mut calls = Calls(Vec::new());
                calls.visit_block(&f.block);
                preparation_called = calls.0.iter().any(|name| name == "prepare_layer_index");
            }
        }
    }
    assert!(
        preparation_called,
        "verification must reach the MissingLayer guard"
    );
    assert!(
        guard.has_situation,
        "verified preparation must reject MissingLayer"
    );
    for driver in drivers() {
        let id = driver.descriptor().id();
        let source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("../driver-{id}/src/lib.rs")),
        )
        .unwrap();
        let mut audit = Audit::default();
        audit.visit_file(&syn::parse_file(&source).unwrap());
        assert!(
            audit.constructors > 0,
            "no internal constructor inspected for {id}"
        );
    }
}

#[test]
fn limit_skips_invalid_geometry_in_parquet_row_group_and_gpkg_page() {
    use arrow_array::{Array, BinaryArray};
    use parquet::arrow::{arrow_reader::ParquetRecordBatchReaderBuilder, ArrowWriter};
    let root = tempfile::tempdir().unwrap();
    let input = std::fs::File::open(structural_fixture("geoparquet")).unwrap();
    let builder = ParquetRecordBatchReaderBuilder::try_new(input).unwrap();
    let metadata = builder
        .metadata()
        .file_metadata()
        .key_value_metadata()
        .cloned();
    let mut reader = builder.build().unwrap();
    let batch = reader.next().unwrap().unwrap();
    assert!(batch.num_rows() > 1);
    let index = batch.schema().index_of("geometry").unwrap();
    let geometries = batch
        .column(index)
        .as_any()
        .downcast_ref::<BinaryArray>()
        .unwrap();
    let values = (0..batch.num_rows())
        .map(|row| {
            if row == 1 {
                Some(b"invalid".as_slice())
            } else if geometries.is_null(row) {
                None
            } else {
                Some(geometries.value(row))
            }
        })
        .collect::<Vec<_>>();
    let mut columns = batch.columns().to_vec();
    columns[index] = Arc::new(BinaryArray::from(values));
    let schema = plenora_io_model::geometry::with_contract_version(batch.schema());
    let poisoned = RecordBatch::try_new(schema.clone(), columns).unwrap();
    let path = root.path().join("tail.parquet");
    let properties = parquet::file::properties::WriterProperties::builder()
        .set_key_value_metadata(metadata)
        .build();
    let mut writer = ArrowWriter::try_new(
        std::fs::File::create(&path).unwrap(),
        schema,
        Some(properties),
    )
    .unwrap();
    writer.write(&poisoned).unwrap();
    writer.close().unwrap();
    let gpkg = root.path().join("tail.gpkg");
    std::fs::copy(structural_fixture("gpkg"), &gpkg).unwrap();
    let connection = rusqlite::Connection::open(&gpkg).unwrap();
    let (table, column): (String, String) = connection
        .query_row(
            "SELECT table_name,column_name FROM gpkg_geometry_columns LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
    let triggers = connection
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger'")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for trigger in triggers {
        connection
            .execute(&format!("DROP TRIGGER {}", quote(&trigger)), [])
            .unwrap();
    }

    connection.execute(&format!("UPDATE {} SET {}=x'00' WHERE rowid=(SELECT rowid FROM {} ORDER BY rowid LIMIT 1 OFFSET 1)", quote(&table),quote(&column),quote(&table)), []).unwrap();
    drop(connection);
    for path in [path, gpkg] {
        let mut args = vec!["read".to_owned(), path.to_string_lossy().into_owned()];
        args.extend(["--layer".to_owned(), "0".to_owned()]);
        assert!(crate::esegui(&args, &CancellationToken::new()).1.is_err());
        args.extend(["--limit".to_owned(), "1".to_owned()]);
        let doc = crate::esegui(&args, &CancellationToken::new())
            .1
            // Motivo fallback: Fa fallire la prova con il campione e la causa, senza nascondere l'errore.
            .unwrap_or_else(|error| panic!("{}: {error:?}", path.display()));
        assert_eq!(doc["rows_read"], 1);
        assert_eq!(doc["truncated"], true);
    }
}

#[test]
fn limit_bounds_shapefile_prevalidation_including_deleted_records() {
    let root = tempfile::tempdir().unwrap();
    for deleted in [false, true] {
        let path = root.path().join(format!("prefix-{deleted}.shp"));
        let csv = root.path().join(format!("source-{deleted}.csv"));
        std::fs::write(&csv, "geometry\nPOINT (0 0)\nPOINT (1 1)\nPOINT (2 2)\n").unwrap();
        let args = vec![
            "convert".to_owned(),
            csv.to_string_lossy().into_owned(),
            path.to_string_lossy().into_owned(),
            "--from".to_owned(),
            "csv".to_owned(),
            "--to".to_owned(),
            "shp".to_owned(),
            "--assume-crs".to_owned(),
            "EPSG:4326".to_owned(),
            "--in-opt".to_owned(),
            "wkt_column=geometry".to_owned(),
            "--out-opt".to_owned(),
            "publish_mode=loose_shapefile_set".to_owned(),
        ];
        crate::esegui(&args, &CancellationToken::new()).1.unwrap();
        if deleted {
            let dbf = path.with_extension("dbf");
            let mut bytes = std::fs::read(&dbf).unwrap();
            let start = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
            bytes[start] = b'*';
            std::fs::write(dbf, bytes).unwrap();
        }
        let mut bytes = std::fs::read(&path).unwrap();
        let mut offset = 100;
        for _ in 0..(if deleted { 2 } else { 1 }) {
            let words = u32::from_be_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
            offset += 8 + words as usize * 2;
        }
        bytes[offset + 8..offset + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let mut args = vec![
            "read".to_owned(),
            path.to_string_lossy().into_owned(),
            "--assume-crs".to_owned(),
            "EPSG:4326".to_owned(),
        ];
        assert!(crate::esegui(&args, &CancellationToken::new()).1.is_err());
        args.extend(["--limit".to_owned(), "1".to_owned()]);
        let doc = crate::esegui(&args, &CancellationToken::new()).1.unwrap();
        assert_eq!(doc["rows_read"], 1);
        assert_eq!(doc["truncated"], true);
    }
}

#[test]
fn l_io1_bytes_use_same_drivers_and_batches() {
    for driver in drivers() {
        let id = driver.descriptor().id();
        if matches!(id, "shp" | "filegdb") {
            continue;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = materialize_point_dataset(driver.as_ref(), &temp);
        let bytes = plenora_io_core::Sorgente::byte(
            path.file_name().unwrap().to_str().unwrap(),
            std::fs::read(&path).unwrap(),
        );
        assert_eq!(
            read_all_batches(driver.as_ref(), path),
            read_all_batches(driver.as_ref(), bytes),
            "{id}"
        );
    }
}

fn l_io1_zip(files: &[(String, Vec<u8>)]) -> plenora_io_core::Sorgente {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(
            name,
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    plenora_io_core::Sorgente::byte("data.zip", zip.finish().unwrap().into_inner())
}

/// Ogni driver legge la stessa voce d'archivio come legge il file: stessi
/// batch, in una cartella dell'archivio e con le maiuscole cambiate.
#[test]
fn l_io1_archives_use_same_drivers_including_shapefile() {
    for driver in drivers() {
        let id = driver.descriptor().id();
        if id == "filegdb" {
            continue;
        }
        let temp = tempfile::tempdir().unwrap();
        let path = materialize_point_dataset(driver.as_ref(), &temp);
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        // Tutto cio' che il writer ha prodotto, con la struttura: anche una
        // directory `x.shp.d` finisce nello ZIP come sottoalbero.
        let mut files = Vec::new();
        let mut pending = vec![temp.path().to_owned()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    pending.push(p);
                    continue;
                }
                let rel = p.strip_prefix(temp.path()).unwrap().to_str().unwrap();
                files.push((
                    format!("Cartella/{}", rel.replace('\\', "/")),
                    std::fs::read(&p).unwrap(),
                ));
            }
        }
        assert!(
            id != "shp" || files.len() > 2,
            "l'insieme Shapefile ha i suoi membri"
        );
        let source = l_io1_zip(&files).voce(format!("cartella/{name}"));
        assert_eq!(
            read_all_batches(driver.as_ref(), path),
            read_all_batches(driver.as_ref(), source),
            "{id}"
        );
    }
}

fn l_io1_open(
    driver: &dyn FormatDriver,
    sorgente: plenora_io_core::Sorgente,
) -> plenora_io_model::Result<Box<dyn plenora_io_core::driver::OpenDatasetHandle>> {
    let mut opts = read_options(driver.descriptor().id());
    let source = sorgente.per_lettura(&mut opts);
    driver.open(source, opts)
}

#[test]
fn l_io1_shapefile_missing_dbf_and_kmz() {
    use plenora_io_model::error_table::Situation;
    let path = structural_fixture("shp");
    let source = l_io1_zip(&[("a.shp".into(), std::fs::read(path).unwrap())]).voce("a.shp");
    assert!(l_io1_open(&driver_shp::ShpDriver, source).is_err());
    let kml = std::fs::read(structural_fixture("kml")).unwrap();
    // Il primo .kml alla radice, non per forza doc.kml; gli altri sono perdita dichiarata.
    let kmz = l_io1_zip(&[
        ("files/altro.kml".into(), kml.clone()),
        ("Principale.kml".into(), kml.clone()),
        ("secondo.kml".into(), kml.clone()),
    ]);
    let plenora_io_core::Sorgente::Byte { dati, .. } = kmz else {
        unreachable!()
    };
    let dataset = l_io1_open(
        &driver_kml::KmlDriver,
        plenora_io_core::Sorgente::byte("data.kmz", std::sync::Arc::clone(&dati)),
    )
    .unwrap();
    let mut reader = dataset.open_layer_reader(&read_request()).unwrap();
    while reader.next_batch().unwrap().is_some() {}
    assert_eq!(reader.loss_report().counts["kml.kmz_document_not_read"], 2);
    // KMZ dentro uno ZIP: annidato, mai un errore di formato KML.
    let zip = l_io1_zip(&[("a.kmz".into(), dati.to_vec())]).voce("a.kmz");
    let error = l_io1_open(&driver_kml::KmlDriver, zip).err().unwrap();
    let rule = Situation::NestedArchive.rule();
    assert_eq!((error.category, error.code), (rule.category, rule.code));
    // KMZ senza .kml alla radice: voce assente.
    let vuoto = l_io1_zip(&[("files/x.kml".into(), kml)]);
    let plenora_io_core::Sorgente::Byte { dati, .. } = vuoto else {
        unreachable!()
    };
    let error = l_io1_open(
        &driver_kml::KmlDriver,
        plenora_io_core::Sorgente::byte("v.kmz", dati),
    )
    .err()
    .unwrap();
    assert_eq!(error.message, Situation::ArchiveEntryMissing.rule().message);
}

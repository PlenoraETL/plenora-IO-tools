//! Le prove di [`super`], in un file loro.
//!
//! Restano un **modulo figlio**: vedono i privati del genitore
//! esattamente come quando stavano dentro di lui, e non allargano di
//! una riga la superficie pubblica del crate.

use super::*;

#[test]
fn native_text_preserves_empty_strings_and_surrounding_whitespace() {
    for value in ["", "  ", "  caf\u{e9}  "] {
        for multiline in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("text.dxf");
            let mut drawing = Drawing::new();
            drawing.header.version = dxf::enums::AcadVersion::R2013;
            let entity = if multiline {
                EntityType::MText(dxf::entities::MText {
                    text: value.to_owned(),
                    ..Default::default()
                })
            } else {
                EntityType::Text(dxf::entities::Text {
                    value: value.to_owned(),
                    ..Default::default()
                })
            };
            drawing.add_entity(Entity::new(entity));
            drawing.save(&mut File::create(&path).unwrap()).unwrap();
            let dataset = DxfDriver
                .open(
                    Source::Path(path),
                    opzioni_lettura().with_assume_crs("EPSG:4326"),
                )
                .unwrap();
            let mut reader = dataset.open_layer_reader(&request()).unwrap();
            let batch = reader.next_batch().unwrap().unwrap();
            let text = batch
                .column(3)
                .as_any()
                .downcast_ref::<StringArray>()
                .unwrap();
            assert!(!text.is_null(0));
            assert_eq!(text.value(0), value, "multiline={multiline}");
        }
    }
}

#[test]
fn native_xref_insert_is_reported_without_rejecting_valid_entities() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("xref.dxf");
    std::fs::write(&path, include_str!("../tests/fixtures/xref.dxf")).unwrap();
    let dataset = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .unwrap();
    assert_eq!(dataset.layers().len(), 2);
    let mut reader = dataset.open_layer_reader(&request()).unwrap();
    let mut rows = 0;
    while let Some(batch) = reader.next_batch().unwrap() {
        rows += batch.num_rows();
    }
    assert_eq!(rows, 1);
    assert_eq!(
        reader
            .loss_report()
            .counts
            .get("native_external_reference_not_followed"),
        Some(&1)
    );
    for layer in &dataset.layers()[1..] {
        let error = dataset.rifiuto_del_layer(layer.id).unwrap();
        assert_eq!(error.category, plenora_io_model::ErrorCategory::Unsupported);
        assert!(!error.message.contains("ESTERNO"));
        assert!(!error.message.contains("progetti"));
        let mut req = request();
        req.layer = layer.id;
        assert_eq!(
            dataset.open_layer_reader(&req).err().unwrap().code,
            error.code
        );
    }
}

#[test]
fn native_entity_metadata_is_declared_without_payload() {
    for (text, category, minimum, rows) in [
        (
            include_str!("../tests/fixtures/line_attrs.dxf"),
            "native_styles_not_preserved",
            4,
            1,
        ),
        (
            include_str!("../tests/fixtures/paperspace.dxf"),
            "native_hierarchy_flattened",
            1,
            2,
        ),
        (
            include_str!("../tests/fixtures/text.dxf"),
            "native_styles_not_preserved",
            1,
            1,
        ),
        (
            include_str!("../tests/fixtures/lwpoly_width.dxf"),
            "native_styles_not_preserved",
            1,
            1,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native.dxf");
        std::fs::write(&path, text).unwrap();
        let dataset = DxfDriver
            .open(
                Source::Path(path),
                opzioni_lettura().with_assume_crs("EPSG:3003"),
            )
            .unwrap();
        let mut reader = dataset.open_layer_reader(&request()).unwrap();
        let batch = reader.next_batch().unwrap().unwrap();
        assert_eq!(batch.num_rows(), rows);
        let report = reader.loss_report();
        assert!(report.counts[category] >= minimum);
        if text.contains("A1") {
            assert_eq!(report.counts["native_feature_id_not_preserved"], 1);
            assert_eq!(report.counts["native_layer_metadata_not_preserved"], 1);
        }
        for example in report.esempi_canonici() {
            assert_eq!(example.posizione.layer_index, Some(0));
            for payload in ["Strade", "DASHED", "MIAAPP", "xdata testo", "Ciao", "A1"] {
                assert!(!example.context.contains(payload));
                assert!(!example.category.contains(payload));
            }
        }
    }
}

/// Opzioni di lettura sul modello unificato.
///
/// Da S4.d il percorso di lettura vive interamente li': la memoria dei
/// batch e' una `InternalMemoryLease`, che esiste solo dentro un
/// `PipelineContext`. `opzioni_lettura()` costruisce ancora il ramo
/// legacy — sparira' in S4.e — e con quello `open` fallisce chiuso.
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
        Err(error) => unreachable!("bundle di test non costruibile: {error:?}"),
    }
}

use plenora_io_core::request::{BatchTarget, ProjectionMode, ReadScope};
use plenora_io_core::WriteLayer;
use plenora_io_model::contract::GeometryType;
use plenora_io_model::crs::CrsResolution;

#[test]
fn r2_blocchi_sani_e_non_rappresentabili_restano_elencati() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("objects.dxf");
    let mut drawing = Drawing::new();
    let mut healthy = Block {
        name: "Healthy".to_owned(),
        ..Block::default()
    };
    healthy
        .entities
        .push(Entity::new(EntityType::ModelPoint(ModelPoint {
            location: DxfPoint::new(1.0, 2.0, 0.0),
            ..Default::default()
        })));
    drawing.add_block(healthy);
    let mut external = Block {
        name: "External".to_owned(),
        ..Block::default()
    };
    external.set_is_xref(true);
    drawing.add_block(external);
    let mut broken = Block {
        name: "Broken".to_owned(),
        ..Block::default()
    };
    broken.entities.push(Entity::new(EntityType::Circle(
        dxf::entities::Circle::default(),
    )));
    drawing.add_block(broken);
    drawing.save(&mut File::create(&path).unwrap()).unwrap();
    let ds = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .unwrap();
    assert_eq!(ds.layers().len(), 4);
    for (index, layer) in ds.layers().iter().enumerate() {
        assert_eq!(layer.id.0 as usize, index);
        let request = ReadRequest {
            layer: layer.id,
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::Complete,
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        };
        if index >= 2 {
            let listed = ds.rifiuto_del_layer(layer.id).unwrap();
            let error = ds.open_layer_reader(&request).err().unwrap();
            assert_eq!(error.code, listed.code);
            assert_eq!(error.message, listed.message);
        } else {
            let mut reader = ds.open_layer_reader(&request).unwrap();
            if index == 1 {
                assert_eq!(reader.next_batch().unwrap().unwrap().num_rows(), 1);
                for example in reader.loss_report().esempi_canonici() {
                    assert_eq!(example.posizione.layer_index, Some(1));
                }
            }
        }
    }
}

#[test]
fn bounded_output_fails_before_exceeding_the_limit() {
    let mut output = BoundedOutput::new(Vec::new(), 3);
    output.write_all(b"ab").unwrap();
    assert!(output.write_all(b"cd").is_err());
    assert!(output.exceeded());
    assert_eq!(output.into_inner(), b"ab");
}

#[test]
fn spool_spills_to_file_without_changing_the_row() {
    let mut spool = DxfSpoolWriter::with_memory_limit(4096, 1);
    spool
        .push(DxfSpoolRow {
            geometry: Some(WkbGeometry {
                value: WkbValue::Point(WkbCoordinate {
                    x: 1.0,
                    y: 2.0,
                    z: None,
                    m: None,
                }),
                dimensions: CoordinateDimensions::Xy,
                srid: None,
            }),
            layer: Some("layer".to_owned()),
            entity_type: Some("POINT".to_owned()),
            text: None,
        })
        .unwrap();
    let storage = spool.finish().unwrap();
    assert!(matches!(storage, DxfSpoolStorage::File(_)));
    let mut reader = storage.reader().unwrap();
    let row = reader
        .next_row(CoordinateDimensions::Xy, &WkbLimits::default())
        .unwrap();
    assert_eq!(row.layer.as_deref(), Some("layer"));
    assert_eq!(row.entity_type.as_deref(), Some("POINT"));
    let geometry = decode_wkb(row.geometry.as_deref().unwrap(), &WkbLimits::default()).unwrap();
    assert_eq!(geometry.dimensions, CoordinateDimensions::Xy);
    assert!(matches!(geometry.value, WkbValue::Point(_)));
}

fn resolved_wgs84() -> ResolvedCrs {
    ResolvedCrs::new(
        Some("EPSG:4326".to_owned()),
        CrsKind::Geographic,
        Some(WGS84_ESRI_WKT.to_owned()),
    )
}

fn wkb(value: WkbValue, dimensions: CoordinateDimensions) -> Vec<u8> {
    encode_wkb(
        &WkbGeometry {
            value,
            dimensions,
            srid: None,
        },
        WkbFlavor::Iso,
    )
    .unwrap()
}

fn request() -> ReadRequest {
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

// Un unico round-trip copre scrittura XYZ, CRS GEODATA embedded e
// rilettura: separarlo duplicherebbe la fixture e ne perderebbe la catena.
#[allow(clippy::too_many_lines)]
#[test]
fn write_then_read_xyz_and_embedded_crs_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.dxf");
    let wkb1 = wkb(
        WkbValue::Point(WkbCoordinate {
            x: 1.0,
            y: 2.0,
            z: Some(7.5),
            m: None,
        }),
        CoordinateDimensions::Xyz,
    );
    let wkb2 = wkb(
        WkbValue::LineString(vec![
            WkbCoordinate {
                x: 3.0,
                y: 4.0,
                z: Some(8.0),
                m: None,
            },
            WkbCoordinate {
                x: 5.0,
                y: 6.0,
                z: Some(9.0),
                m: None,
            },
        ]),
        CoordinateDimensions::Xyz,
    );
    let mut geometry_contract = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        true,
    );
    geometry_contract.dimensions = CoordinateDimensions::Xyz;
    geometry_contract.set_exact_geometry_types(vec![GeometryType::Point, GeometryType::LineString]);
    let field =
        with_geometry_contract_metadata(&geometry_field(GEOMETRY, "EPSG:4326"), &geometry_contract);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            field,
            Field::new("val", DataType::Int64, true),
        ])));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![
                Some(wkb1.as_slice()),
                Some(wkb2.as_slice()),
            ])),
            Arc::new(arrow_array::Int64Array::from(vec![1i64, 2])),
        ],
    )
    .unwrap();

    let driver = DxfDriver;
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "l".to_owned(),
            contract: DataContract {
                schema: plenora_io_model::geometry::with_contract_version(schema),
                geometry: Some(geometry_contract),
            },
        }],
    };
    let mut w = driver
        .create(Sink::Path(out.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    let planned_fidelity = w.fidelity_assessment();
    assert_eq!(
        planned_fidelity.level,
        plenora_io_core::Fidelity::Approximating
    );
    assert!(!planned_fidelity
        .ragioni_canoniche()
        .any(|reason| { reason.code == plenora_io_core::FidelityReasonCode::AttributeLoss }));
    w.write(&batch).unwrap();
    let published = w.finish().unwrap();
    // "val" non è rappresentabile in DXF -> dichiarato come perdita (Approximating).
    assert!(!published.loss.is_empty());
    assert_eq!(
        published.fidelity.level,
        plenora_io_core::Fidelity::Approximating
    );
    assert!(published
        .fidelity
        .ragioni_canoniche()
        .any(|reason| reason.detail.contains("occorrenze")));

    let ds = driver.open(Source::Path(out), opzioni_lettura()).unwrap();
    assert_eq!(
        ds.fidelity_assessment().level,
        plenora_io_core::Fidelity::Approximating
    );
    let output_geometry = ds.layers()[0].contract.geometry.as_ref().unwrap();
    assert_eq!(output_geometry.dimensions, CoordinateDimensions::Xyz);
    assert_eq!(output_geometry.crs.id(), Some("EPSG:4326"));
    let mut r = ds.open_layer_reader(&request()).unwrap();
    let rb = r.next_batch().unwrap().unwrap();
    assert_eq!(rb.num_rows(), 2);
    let geometry = rb.column(0).as_any().downcast_ref::<BinaryArray>().unwrap();
    let decoded: Vec<WkbGeometry> = (0..geometry.len())
        .map(|index| decode_wkb(geometry.value(index), &WkbLimits::default()).unwrap())
        .collect();
    assert!(decoded
        .iter()
        .all(|value| value.dimensions == CoordinateDimensions::Xyz));
    assert!(decoded.iter().any(|value| matches!(
        &value.value,
        WkbValue::Point(point) if point.z == Some(7.5)
    )));
    assert!(decoded.iter().any(|value| matches!(
        &value.value,
        WkbValue::LineString(points)
            if points.first().and_then(|point| point.z) == Some(8.0)
                && points.last().and_then(|point| point.z) == Some(9.0)
    )));
}

#[test]
fn insert_block_is_exploded_and_translated() {
    // Blocco BOX = una LINE (0,0)-(1,0) su layer "0"; un INSERT lo colloca a
    // (10,5) su layer MYLAYER. L'esplosione deve tradurre la LINE a
    // (10,5)-(11,5) ed ereditare il layer dell'INSERT.
    let dxf = "\
0\nSECTION\n2\nBLOCKS\n\
0\nBLOCK\n8\n0\n2\nBOX\n10\n0.0\n20\n0.0\n30\n0.0\n\
0\nLINE\n8\n0\n10\n0.0\n20\n0.0\n30\n0.0\n11\n1.0\n21\n0.0\n31\n0.0\n\
0\nENDBLK\n\
0\nENDSEC\n\
0\nSECTION\n2\nENTITIES\n\
0\nINSERT\n8\nMYLAYER\n2\nBOX\n10\n10.0\n20\n5.0\n30\n0.0\n\
0\nENDSEC\n0\nEOF\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blk.dxf");
    std::fs::write(&path, dxf).unwrap();
    let drawing = Drawing::load_file(&path).unwrap();
    let (batch, _loss, _contract) =
        build_batch(&drawing, resolved_wgs84(), DxfQuote::predefinite()).unwrap();

    let geom = batch
        .column(0)
        .as_any()
        .downcast_ref::<BinaryArray>()
        .unwrap();
    let layers = batch
        .column(1)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let types = batch
        .column(2)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    let mut found = false;
    for i in 0..batch.num_rows() {
        if types.value(i) == "LINE" {
            if let WkbValue::LineString(points) = decode_wkb(geom.value(i), &WkbLimits::default())
                .unwrap()
                .value
            {
                assert!((points[0].x - 10.0).abs() < 1e-6 && (points[0].y - 5.0).abs() < 1e-6);
                assert!((points[1].x - 11.0).abs() < 1e-6 && (points[1].y - 5.0).abs() < 1e-6);
                assert_eq!(layers.value(i), "MYLAYER");
                found = true;
            }
        }
    }
    assert!(found, "la LINE del blocco esploso non è stata trovata");
}

#[test]
fn missing_geodata_requires_explicit_assumption() {
    let drawing = Drawing::new();
    let error = resolve_dxf_crs(&drawing, &opzioni_lettura()).unwrap_err();
    assert!(error.to_string().contains("assume-crs"));

    let resolved =
        resolve_dxf_crs(&drawing, &opzioni_lettura().with_assume_crs("EPSG:3857")).unwrap();
    assert_eq!(resolved.id.as_deref(), Some("EPSG:3857"));
}

/// Due `GEODATA` con definizioni diverse sono due dichiarazioni del CRS del
/// disegno: vinceva la prima, e l'altra non lasciava traccia. Due definizioni
/// uguali non sono un conflitto.
#[test]
fn due_geodata_discordi_sono_rifiutati() {
    let mut drawing = Drawing::new();
    for definizione in [WGS84_ESRI_WKT, "EPSG:3857"] {
        drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
            coordinate_system_definition: definizione.to_owned(),
            ..Default::default()
        })));
    }
    let errore = resolve_dxf_crs(&drawing, &opzioni_lettura()).unwrap_err();
    assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);

    let mut concordi = Drawing::new();
    for _ in 0..2 {
        concordi.add_object(Object::new(ObjectType::GeoData(GeoData {
            coordinate_system_definition: WGS84_ESRI_WKT.to_owned(),
            ..Default::default()
        })));
    }
    let risolto = resolve_dxf_crs(&concordi, &opzioni_lettura()).unwrap();
    assert_eq!(risolto.id.as_deref(), Some("EPSG:4326"));
}

fn con_geodata(definizione: &str) -> Drawing {
    let mut drawing = Drawing::new();
    drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
        coordinate_system_definition: definizione.to_owned(),
        ..Default::default()
    })));
    drawing
}

/// Una definizione che dichiara due codici EPSG diversi, in una delle tre forme
/// o fra due di esse, non dice quale valga: vinceva la prima occorrenza della
/// prima forma trovata. L'alias di un datum non e' il CRS e non conta; codici
/// uguali ripetuti non sono un conflitto.
#[test]
fn codici_epsg_discordi_nella_definizione_sono_rifiutati() {
    let discordi = [
        "EPSG:3003 EPSG:32632",
        "urn:ogc:def:crs:EPSG::3003 / EPSG:4326",
        r#"<Dictionary><Alias id="3003" type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias><Alias id="32632" type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        r#"<Dictionary><Alias id = '3003' type = 'CoordinateSystem'><Namespace>EPSG Code</Namespace></Alias><Alias id="4326" type="coordinatesystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
    ];
    for definizione in discordi {
        let errore =
            resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()).expect_err(definizione);
        assert_eq!(
            errore.category,
            plenora_io_model::ErrorCategory::Crs,
            "{definizione}"
        );
        assert!(!errore.message.contains("3003"), "{}", errore.message);
    }

    let concordi = [
        // `EPSG:3003 EPSG:3003` non e' piu' fra i concordi: un testo che non e'
        // l'identificatore non ne dichiara uno (vedi
        // `un_epsg_nel_testo_della_definizione_non_e_l_identificatore`).
        ("EPSG:3003", "EPSG:3003"),
        (
            r#"<Dictionary><Alias id="6326" type="Datum"><Namespace>EPSG Code</Namespace></Alias><Alias id="4326" type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
            "EPSG:4326",
        ),
        (WGS84_ESRI_WKT, "EPSG:4326"),
        // Il nome di un WKT e' testo libero, non un identificatore: conta solo
        // l'`AUTHORITY` della radice. Fino a qui l'`EPSG:3003` del nome entrava
        // fra i codici dichiarati.
        (
            r#"PROJCS["EPSG:3003 Monte Mario",GEOGCS["Monte Mario"],AUTHORITY["EPSG","32632"]]"#,
            "EPSG:32632",
        ),
    ];
    for (definizione, atteso) in concordi {
        let risolto = match resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()) {
            Ok(risolto) => risolto,
            Err(errore) => panic!("{definizione}: {errore}"),
        };
        assert_eq!(risolto.id.as_deref(), Some(atteso));
    }
}

/// Un `GEODATA` che dichiara EPSG:4326 e un `--assume-crs` diverso: il
/// resolver prendeva il codice incorporato e taceva l'opzione. Il rifiuto
/// esiste anche nel controllo comune di `with_read_budget`; qui si prova che
/// il resolver non decide da se' di ignorare l'opzione, e che l'apertura
/// completa rifiuta. Lo stesso identificatore in minuscolo resta ammesso.
#[test]
fn assume_crs_in_conflitto_col_geodata_e_rifiutato() {
    let drawing = con_geodata(WGS84_ESRI_WKT);
    let errore = resolve_dxf_crs(&drawing, &opzioni_lettura().with_assume_crs("EPSG:3857"))
        .expect_err("--assume-crs contraddice il GEODATA");
    assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);
    let concorde =
        resolve_dxf_crs(&drawing, &opzioni_lettura().with_assume_crs("epsg:4326")).unwrap();
    assert_eq!(concorde.id.as_deref(), Some("EPSG:4326"));

    // L'apertura completa: un DXF scritto dal driver con GEODATA EPSG:4326.
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("geodata.dxf");
    let punto = wkb(
        WkbValue::Point(WkbCoordinate {
            x: 1.0,
            y: 2.0,
            z: None,
            m: None,
        }),
        CoordinateDimensions::Xy,
    );
    let mut geometria = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        true,
    );
    geometria.set_exact_geometry_types(vec![GeometryType::Point]);
    let campo = with_geometry_contract_metadata(&geometry_field(GEOMETRY, "EPSG:4326"), &geometria);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![campo])));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![Arc::new(BinaryArray::from(vec![Some(punto.as_slice())]))],
    )
    .unwrap();
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "l".to_owned(),
            contract: DataContract {
                schema: plenora_io_model::geometry::with_contract_version(schema),
                geometry: Some(geometria),
            },
        }],
    };
    let mut writer = DxfDriver
        .create(Sink::Path(out.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();
    let Err(errore) = DxfDriver.open(
        Source::Path(out.clone()),
        opzioni_lettura().with_assume_crs("EPSG:3857"),
    ) else {
        panic!("--assume-crs in conflitto col GEODATA: ignorato");
    };
    assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);
    assert!(DxfDriver
        .open(
            Source::Path(out),
            opzioni_lettura().with_assume_crs("EPSG:4326")
        )
        .is_ok());
}

/// Un `EPSG:<codice>` nel **testo** di un WKT o di un XML non e' un
/// identificatore: e' un nome, un commento, una descrizione. Il riconoscimento
/// testuale lo prendeva ovunque, e un proiettato senza `AUTHORITY` di radice
/// che nel nome citava il proprio CRS base usciva EPSG:4326, geografico, senza
/// alcun segnale. La forma testuale vale solo per una definizione che **e'**
/// l'identificatore.
#[test]
fn un_epsg_nel_testo_della_definizione_non_e_l_identificatore() {
    let nel_testo = [
        r#"PROJCS["Locale basato su EPSG:4326",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],UNIT["metre",1]]"#,
        "<Dictionary><CoordinateSystem><Description>derivato da EPSG:4326</Description></CoordinateSystem></Dictionary>",
        "EPSG:4326 (approssimato)",
    ];
    for definizione in nel_testo {
        let errore =
            resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()).expect_err(definizione);
        assert_eq!(
            errore.category,
            plenora_io_model::ErrorCategory::Crs,
            "{definizione}"
        );
        // Con l'opzione si nomina solo il WKT ben formato senza autorita':
        // un XML senza alias e un testo libero non sono definizioni che il
        // bordo sappia leggere, e l'opzione non le nomina (dal 24/10).
        let assunto = resolve_dxf_crs(
            &con_geodata(definizione),
            &opzioni_lettura().with_assume_crs("EPSG:32632"),
        );
        if plenora_io_model::crs_definizione::sembra_wkt(definizione) {
            let risolto = match assunto {
                Ok(risolto) => risolto,
                Err(errore) => panic!("{definizione}: {errore}"),
            };
            assert_eq!(risolto.id.as_deref(), Some("EPSG:32632"), "{definizione}");
        } else {
            let errore = assunto.expect_err(definizione);
            assert_eq!(
                errore.code,
                plenora_io_model::IoErrorCode::Crs,
                "{definizione}"
            );
        }
    }

    // La definizione che e' l'identificatore resta riconosciuta.
    for (definizione, atteso) in [
        ("EPSG:3003", "EPSG:3003"),
        (" epsg:3003 ", "EPSG:3003"),
        ("urn:ogc:def:crs:EPSG::3003", "EPSG:3003"),
        ("urn:ogc:def:crs:EPSG:9.9.1:3003", "EPSG:3003"),
    ] {
        let risolto = match resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()) {
            Ok(risolto) => risolto,
            Err(errore) => panic!("{definizione}: {errore}"),
        };
        assert_eq!(risolto.id.as_deref(), Some(atteso), "{definizione}");
    }
}

#[test]
fn geodata_epsg_is_resolved_without_fallback() {
    let mut drawing = Drawing::new();
    drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
        coordinate_system_definition: WGS84_ESRI_WKT.to_owned(),
        ..Default::default()
    })));
    let resolved = resolve_dxf_crs(&drawing, &opzioni_lettura()).unwrap();
    assert_eq!(resolved.id.as_deref(), Some("EPSG:4326"));
    assert_eq!(resolved.kind, CrsKind::Geographic);
    assert_eq!(resolved.definition.as_deref(), Some(WGS84_ESRI_WKT));
}

/// Un WKT 1 di GDAL porta `AUTHORITY` annidati prima di quello della radice,
/// e un proiettato contiene il `GEOGCS` del proprio CRS base: l'identificatore
/// e' quello della radice, il genere e' proiettato, l'ordine memorizzato e'
/// `easting_northing`. Prima della correzione usciva EPSG:7030 (lo
/// `SPHEROID`) con genere geografico.
#[test]
fn geodata_wkt_uses_the_root_identifier_and_projected_kind() {
    let definition = r#"PROJCS["WGS 84 / UTM zone 32N",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433],AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],UNIT["metre",1],AXIS["Easting",EAST],AXIS["Northing",NORTH],AUTHORITY["EPSG","32632"]]"#;
    let mut drawing = Drawing::new();
    drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
        coordinate_system_definition: definition.to_owned(),
        ..Default::default()
    })));
    let resolved = resolve_dxf_crs(&drawing, &opzioni_lettura()).unwrap();
    assert_eq!(resolved.id.as_deref(), Some("EPSG:32632"));
    assert_eq!(resolved.kind, CrsKind::Projected);
    assert_eq!(
        resolved.axis_order,
        plenora_io_model::crs::AxisOrder::EastingNorthing
    );
}

#[test]
fn unresolved_geodata_is_preserved_in_typed_error() {
    let definition = "LOCAL_CS[\"survey-grid-secret\"]";
    let mut drawing = Drawing::new();
    drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
        coordinate_system_definition: definition.to_owned(),
        ..Default::default()
    })));

    let error = resolve_dxf_crs(&drawing, &opzioni_lettura()).unwrap_err();
    assert_eq!(error.code, plenora_io_model::IoErrorCode::CrsUnresolved);
    assert_eq!(error.driver.as_deref(), Some("dxf"));
    assert!(!error.to_string().contains("survey-grid-secret"));
}

#[test]
fn fuzz_entrypoint_accepts_minimal_ascii_dxf() {
    let dxf = b"0\nSECTION\n2\nENTITIES\n0\nPOINT\n10\n1\n20\n2\n30\n3\n0\nENDSEC\n0\nEOF\n";
    assert_eq!(__fuzz_read_dxf(dxf).unwrap(), 1);
}

/// Un `BLOCK` che non arriva mai a `ENDBLK` finisce, invece di non finire.
///
/// Undici righe tenevano il lettore occupato per sempre. `Entity::read`
/// restituisce `Ok(None)` senza consumare niente quando trova `0/ENDSEC`,
/// e il ciclo di `read_block` riprendeva la stessa coppia all'infinito,
/// allocando a ogni giro: non lentezza, lavoro senza fine, su un ingresso
/// che chiunque puo' fabbricare.
///
/// L'ha trovato la fuzz smoke -- e l'ha trovato solo dopo che il job ha
/// ricominciato a costruire tutti i target. Qui la stessa cosa e' una prova
/// che costa millisecondi e non dipende da quale input il fuzzer peschi.
///
/// La prova e' che **ritorni**: `assert` sull'esito verrebbe dopo, e se il
/// difetto tornasse questa prova non fallirebbe -- resterebbe appesa. E' il
/// motivo per cui il seme versionato in `fuzz/seeds/dxf_reader/` le sta
/// accanto: li' il tetto di libFuzzer trasforma l'attesa in un rosso.
#[test]
fn un_blocco_senza_endblk_non_gira_a_vuoto() {
    let dxf = b"0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nsenza-endblk\n0\nENDSEC\n0\nEOF\n";
    assert!(
        __fuzz_read_dxf(dxf).is_err(),
        "un BLOCK non terminato non e' un documento leggibile"
    );
}

/// Il caso del soak di `dxf_reader` del 2026-10-05, byte per byte.
///
/// 235 byte che sulla 4.0.0 e sulla 4.1.0 finivano in un'allocazione da sei
/// gigabyte e in un abort senza busta. `SectionTypeSettings::read`, su un
/// codice che non e' suo, rimetteva la coppia nell'iteratore e restituiva
/// `Some` di un valore vuoto senza consumare niente; il ciclo di
/// `apply_custom_reader_sectionsettings` la richiamava sulla stessa coppia
/// all'infinito, spingendo un elemento a ogni giro.
///
/// Come per `un_blocco_senza_endblk_non_gira_a_vuoto`, la prova e' che la
/// chiamata **ritorni**; il seme versionato in `fuzz/seeds/dxf_reader/` le sta
/// accanto perche' li' il tetto di libFuzzer trasforma un ritorno mancato in un
/// rosso, e la prova della CLI in `crates/plenora-io-tools/tests/` la ripete
/// sul binario con un tempo massimo.
#[test]
fn il_caso_del_soak_sectionsettings_ritorna_con_un_errore() {
    let caso = include_bytes!("../../../fuzz/seeds/dxf_reader/sectionsettings-senza-progresso.dxf");
    assert_eq!(
        caso.len(),
        235,
        "il seme e' il caso originale, non una riduzione"
    );
    assert!(__fuzz_read_dxf(caso).is_err());
}

/// La forma minima della stessa classe: un `SectionTypeSettings` aperto da
/// `1` e seguito da un codice che nessuno dei suoi campi conosce.
///
/// Prova la guardia sul ciclo di `apply_custom_reader_sectionsettings` senza
/// dipendere dai byte del fuzzer, e su **entrambi** i lettori: quello completo
/// (`Drawing::load`) e quello progressivo che usa la CLI, dove la sezione
/// `OBJECTS` viene letta prima di `ENTITIES`.
#[test]
fn un_section_type_settings_che_non_consuma_si_rifiuta() {
    let dxf = b"0\nSECTION\n2\nOBJECTS\n0\nSECTIONSETTINGS\n1\nSectionTypeSettings\n72\n0\n0\nENDSEC\n0\nEOF\n";
    assert!(
        __fuzz_read_dxf(dxf).is_err(),
        "lettore completo: un giro senza progresso e' un errore"
    );
    let progressivo = dxf::DrawingEntityReader::load(std::io::Cursor::new(dxf.to_vec()));
    assert!(
        progressivo.is_err(),
        "lettore progressivo: un giro senza progresso e' un errore"
    );
}

/// Le guardie dei due cicli di `SectionSettings` non scattano su un documento
/// legittimo: un `SectionTypeSettings` con due `SectionGeometrySettings`,
/// scritto dal fork stesso e riletto.
///
/// `SectionGeometrySettings::read` non restituisce mai `Some` senza consumare
/// -- lo apre la coppia `90`, che legge -- e una prova ostile per lei non si
/// puo' costruire. Si prova invece che la guardia preventiva sul suo ciclo non
/// rifiuti cio' che va letto, che e' il modo in cui una guardia sbaglia.
///
/// Un solo `SectionTypeSettings` e non due: il lettore upstream legge la `1`
/// che apre il secondo come nome del file del primo, e li fonde. E' un difetto
/// di semantica del lettore, indipendente dalle guardie -- misurato sul fork
/// senza la correzione, con lo stesso esito -- e questa prova non lo fissa.
#[test]
fn le_guardie_di_sectionsettings_lasciano_passare_un_documento_valido() {
    use dxf::objects::SectionSettings;
    use dxf::{SectionGeometrySettings, SectionTypeSettings};

    let geometria = |tipo: i32| SectionGeometrySettings {
        section_type: tipo,
        geometry_count: 1,
        ..Default::default()
    };
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2018;
    drawing.add_object(Object::new(ObjectType::SectionSettings(SectionSettings {
        section_type: 1,
        geometry_settings: vec![SectionTypeSettings {
            section_type: 1,
            geometry_settings: vec![geometria(1), geometria(2)],
            ..Default::default()
        }],
        ..Default::default()
    })));
    let mut byte = Vec::new();
    drawing.save(&mut byte).unwrap();

    let riletto = Drawing::load(&mut std::io::Cursor::new(byte)).unwrap();
    let lette: Vec<_> = riletto
        .objects()
        .filter_map(|o| match o.specific {
            ObjectType::SectionSettings(ref ss) => Some(ss.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lette.len(), 1);
    assert_eq!(lette[0].geometry_settings.len(), 1);
    let tipi: Vec<i32> = lette[0].geometry_settings[0]
        .geometry_settings
        .iter()
        .map(|g| g.section_type)
        .collect();
    assert_eq!(tipi, [1, 2]);
}

/// `TableCellStyle::read` consuma sempre la coppia `7` da cui parte, ma il
/// ciclo di `apply_custom_reader_tablestyle` che la rimette indietro e la
/// richiama non ha modo di saperlo: la guardia lo pretende. Anche qui la prova
/// ostile non esiste, e si prova che la guardia non rifiuti tre stili validi.
///
/// Scritto a mano e non dal fork: `TableCellStyle::read` consuma la coppia `0`
/// che chiude l'oggetto invece di rimetterla indietro, e un `TABLESTYLE` il cui
/// ultimo stile arriva fino alla `0` non si rilegge -- anche senza la
/// correzione. Qui una coppia `40` chiude l'ultimo stile prima della `0`.
#[test]
fn la_guardia_di_tablestyle_lascia_passare_un_documento_valido() {
    let dxf = b"0\nSECTION\n2\nOBJECTS\n0\nTABLESTYLE\n7\nA\n140\n2.5\n7\nB\n140\n2.5\n7\nC\n140\n2.5\n40\n1.0\n0\nENDSEC\n0\nEOF\n";
    let riletto = Drawing::load(&mut std::io::Cursor::new(dxf.to_vec())).unwrap();
    let nomi: Vec<String> = riletto
        .objects()
        .filter_map(|o| match o.specific {
            dxf::objects::ObjectType::TableStyle(ref ts) => Some(ts.cell_styles.clone()),
            _ => None,
        })
        .flatten()
        .map(|s| s.name)
        .collect();
    assert_eq!(nomi, ["A", "B", "C"]);
}

/// Una `LINE` con `livelli` gruppi annidati: `102/{...}` oppure, in XDATA,
/// `1002/{`.
fn linea_con_gruppi_annidati(livelli: usize, xdata: bool) -> Vec<u8> {
    let mut testo = String::from("0\nSECTION\n2\nENTITIES\n0\nLINE\n");
    if xdata {
        testo.push_str("10\n0\n20\n0\n11\n1\n21\n1\n1001\nAPP\n");
        testo.push_str(&"1002\n{\n".repeat(livelli));
        testo.push_str(&"1002\n}\n".repeat(livelli));
    } else {
        testo.push_str(&"102\n{a\n".repeat(livelli));
        testo.push_str(&"102\n}\n".repeat(livelli));
        testo.push_str("10\n0\n20\n0\n11\n1\n21\n1\n");
    }
    testo.push_str("0\nENDSEC\n0\nEOF\n");
    testo.into_bytes()
}

/// Lo stack del thread principale di Windows: il piu' piccolo su cui la CLI
/// legge un DXF. Le prove sui gruppi annidati girano in un thread di questa
/// misura, cosi' che un'eventuale crescita del consumo per livello si veda qui
/// e non in produzione.
const STACK_DEL_THREAD_PRINCIPALE_WINDOWS: usize = 1024 * 1024;

fn in_uno_stack_da_un_mebibyte<T: Send + 'static>(prova: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(STACK_DEL_THREAD_PRINCIPALE_WINDOWS)
        .spawn(prova)
        .expect("il thread di prova parte")
        .join()
        .expect("la prova non trabocca lo stack")
}

/// I gruppi annidati si leggono per ricorsione, e senza tetto un ingresso di
/// pochi megabyte esauriva lo stack: un abort senza busta, della stessa
/// famiglia del caso del soak -- un ingresso ostile che esaurisce una risorsa
/// invece di essere rifiutato. Sessantamila livelli stanno sotto il tetto di
/// byte dell'entry point di fuzz, e senza la correzione bastano a far
/// traboccare lo stack.
#[test]
fn i_gruppi_annidati_oltre_il_tetto_si_rifiutano_invece_di_esaurire_lo_stack() {
    in_uno_stack_da_un_mebibyte(|| {
        for xdata in [false, true] {
            let dxf = linea_con_gruppi_annidati(60_000, xdata);
            assert!(
                dxf.len() < 1_048_576,
                "sotto il tetto dell'entry point di fuzz"
            );
            assert!(__fuzz_read_dxf(&dxf).is_err(), "xdata={xdata}");
        }
    });
}

/// Il tetto e' un confine, non un divieto: 256 livelli si leggono, 257 no. E si
/// leggono in un MiB di stack, quello del thread principale di Windows, anche
/// in una build non ottimizzata.
#[test]
fn il_tetto_dei_gruppi_annidati_e_esattamente_duecentocinquantasei() {
    in_uno_stack_da_un_mebibyte(|| {
        for xdata in [false, true] {
            assert_eq!(
                __fuzz_read_dxf(&linea_con_gruppi_annidati(256, xdata)).unwrap(),
                1,
                "xdata={xdata}: 256 livelli sono leggibili"
            );
            assert!(
                __fuzz_read_dxf(&linea_con_gruppi_annidati(257, xdata)).is_err(),
                "xdata={xdata}: 257 livelli si rifiutano"
            );
        }
    });
}

/// Un BLOCK la cui LINE porta un difetto, e un INSERT che lo usa.
fn blocco_con_linea_difettosa(difetto: &str) -> Vec<u8> {
    let mut testo = String::from("0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n10\n0\n20\n0\n0\nLINE\n");
    testo.push_str(difetto);
    testo.push_str(
        "0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\nB\n10\n0\n20\n0\n0\nENDSEC\n0\nEOF\n",
    );
    testo.into_bytes()
}

/// Rilevato in revisione: dentro BLOCKS, `EntityIter` trasformava l'errore
/// della LINE in fine sequenza, la guardia di progresso di `read_block`
/// passava -- qualcosa era stato consumato --, e il BLOCK veniva accettato
/// **senza la LINE**: l'INSERT esplodeva in zero righe e la lettura riusciva.
/// Perdita silenziosa, e non solo per la profondita': un `10/abc` faceva lo
/// stesso, gia' sulla 4.1.0.
///
/// Ora ogni errore che `EntityIter` o `ObjectIter` inghiottono ferma
/// l'iteratore, e il documento si rifiuta. La prova e' su entrambi i lettori:
/// quello completo e quello progressivo della CLI.
#[test]
fn una_linea_illeggibile_dentro_un_blocco_rifiuta_il_documento() {
    let difetti = [
        (
            "profondita",
            format!(
                "10\n0\n20\n0\n11\n1\n21\n1\n1001\nAPP\n{}{}",
                "1002\n{\n".repeat(257),
                "1002\n}\n".repeat(257)
            ),
        ),
        ("coordinata", String::from("10\nabc\n20\n0\n11\n1\n21\n1\n")),
    ];
    for (nome, difetto) in difetti {
        let dxf = blocco_con_linea_difettosa(&difetto);
        let completo = in_uno_stack_da_un_mebibyte({
            let dxf = dxf.clone();
            move || __fuzz_read_dxf(&dxf).is_err()
        });
        assert!(
            completo,
            "{nome}: lettore completo, il BLOCK non si accetta senza la LINE"
        );

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("blocco.dxf");
        std::fs::write(&path, &dxf).unwrap();
        let aperto = in_uno_stack_da_un_mebibyte(move || {
            DxfDriver
                .open(
                    Source::Path(path),
                    opzioni_lettura().with_assume_crs("EPSG:4326"),
                )
                .is_err()
        });
        assert!(
            aperto,
            "{nome}: lettore progressivo, il BLOCK non si accetta senza la LINE"
        );
    }
}

/// Lo stesso nella sezione OBJECTS: un oggetto illeggibile interrompeva
/// `ObjectIter`, e se dopo veniva `0/ENDSEC` il documento passava senza gli
/// oggetti che seguivano -- un `GEODATA` fra loro avrebbe cambiato il CRS.
#[test]
fn un_oggetto_illeggibile_rifiuta_il_documento() {
    let dxf = b"0\nSECTION\n2\nOBJECTS\n0\nDICTIONARY\n5\nnon-esadecimale\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n1\n21\n1\n0\nENDSEC\n0\nEOF\n";
    assert!(__fuzz_read_dxf(dxf).is_err());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("oggetto.dxf");
    std::fs::write(&path, dxf).unwrap();
    assert!(DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .is_err());
}

// --- documenti accettati con dati mancanti o alterati -------------------------
//
// La classe trovata nella seconda revisione di #23: un documento che il lettore
// accettava senza errore, con una parte persa o sostituita da un default. Ogni
// prova ha il suo controllo -- lo stesso documento senza il difetto, che si
// legge -- perche' un rifiuto per un'altra ragione la renderebbe vuota.

/// L'esito dei due lettori: quello completo (`Drawing::load`, l'entry point di
/// fuzz) e quello progressivo della CLI (`DxfDriver::open`). `Ok(righe)` o
/// `Err(())`.
fn esito_dei_due_lettori(
    dxf: &[u8],
) -> (
    std::result::Result<usize, ()>,
    std::result::Result<usize, ()>,
) {
    let completo = __fuzz_read_dxf(dxf).map_err(|_| ());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("prova.dxf");
    std::fs::write(&path, dxf).unwrap();
    let progressivo = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .map_err(|_| ())
        .and_then(|dataset| {
            let mut reader = dataset
                .open_layer_reader(&plenora_io_core::request::ReadRequest {
                    layer: LayerId(0),
                    projected_fields: None,
                    projection_mode: ProjectionMode::BestEffort,
                    pruning_predicate: None,
                    spatial_pruning_hint: None,
                    scope: ReadScope::Complete,
                    batch_target: BatchTarget::default(),
                    cancellation: CancellationToken::default(),
                })
                .map_err(|_| ())?;
            let mut righe = 0;
            while let Some(batch) = reader.next_batch().map_err(|_| ())? {
                righe += batch.num_rows();
            }
            Ok(righe)
        });
    (completo, progressivo)
}

fn rifiutato(nome: &str, dxf: &[u8]) {
    let (completo, progressivo) = esito_dei_due_lettori(dxf);
    assert!(
        completo.is_err(),
        "{nome}: il lettore completo accetta {completo:?}"
    );
    assert!(
        progressivo.is_err(),
        "{nome}: il lettore progressivo accetta {progressivo:?}"
    );
}

fn letto(nome: &str, dxf: &[u8], righe: usize) {
    let (completo, progressivo) = esito_dei_due_lettori(dxf);
    assert_eq!(completo, Ok(righe), "{nome}: controllo, lettore completo");
    assert_eq!(
        progressivo,
        Ok(righe),
        "{nome}: controllo, lettore progressivo"
    );
}

fn entita(corpo: &str) -> Vec<u8> {
    format!("0\nSECTION\n2\nENTITIES\n{corpo}0\nENDSEC\n0\nEOF\n").into_bytes()
}

const LINEA: &str = "0\nLINE\n10\n0\n20\n0\n11\n1\n21\n1\n";

/// Un tipo di entita' che il lettore non conosce era consumato e scartato, e
/// il rifiuto delle entita' non gestite del driver non veniva raggiunto: il
/// documento si leggeva senza di lei. Lo stesso per una DIMENSION senza un
/// sottotipo riconosciuto, saltata con `continue`.
#[test]
fn un_entita_di_tipo_sconosciuto_rifiuta_il_documento() {
    letto("controllo", &entita(LINEA), 1);
    rifiutato(
        "tipo sconosciuto",
        &entita(&format!("{LINEA}0\nLINEE\n8\n0\n10\n0\n20\n0\n")),
    );
    rifiutato(
        "DIMENSION senza sottotipo",
        &entita(&format!(
            "{LINEA}0\nDIMENSION\n8\n0\n100\nAcDbDimension\n70\n0\n"
        )),
    );
}

/// Dentro un BLOCK l'entita' sconosciuta conta se il blocco viene esploso: un
/// INSERT che lo usa si rifiuta, un blocco che nessuno inserisce non produce
/// righe e non cambia l'esito.
#[test]
fn un_blocco_con_un_entita_sconosciuta_si_rifiuta_quando_e_inserito() {
    let blocco = |corpo_del_blocco: &str, modello: &str| {
        format!(
            "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n10\n0\n20\n0\n{corpo_del_blocco}0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{modello}0\nENDSEC\n0\nEOF\n"
        )
        .into_bytes()
    };
    let insert = "0\nINSERT\n2\nB\n10\n0\n20\n0\n";
    letto("controllo", &blocco(LINEA, insert), 1);
    rifiutato(
        "blocco inserito",
        &blocco(&format!("{LINEA}0\nLINEE\n10\n0\n"), insert),
    );
    letto(
        "blocco non inserito",
        &blocco(&format!("{LINEA}0\nLINEE\n10\n0\n"), LINEA),
        1,
    );
}

/// Una riga di codice vuota era la fine dell'ingresso: un DXF con una riga
/// vuota in testa si leggeva come un documento vuoto. Un codice senza la riga
/// del valore era un valore vuoto.
#[test]
fn una_riga_vuota_non_e_la_fine_del_documento() {
    let documento = entita(LINEA);
    letto("controllo", &documento, 1);
    let mut con_riga_vuota = b"\n".to_vec();
    con_riga_vuota.extend_from_slice(&documento);
    rifiutato("riga vuota in testa", &con_riga_vuota);
    let mut in_mezzo = b"0\nSECTION\n2\nENTITIES\n".to_vec();
    in_mezzo.extend_from_slice(b"\n");
    in_mezzo.extend_from_slice(LINEA.as_bytes());
    in_mezzo.extend_from_slice(b"0\nENDSEC\n0\nEOF\n");
    rifiutato("riga vuota in mezzo", &in_mezzo);
    rifiutato(
        "codice senza valore",
        b"0\nSECTION\n2\nENTITIES\n0\nLINE\n10\n0\n20\n0\n11\n1\n21",
    );
}

/// `\U+ZZZZ` e un surrogato diventavano `?`; una barra negli ultimi sei
/// caratteri della riga spariva con cio' che la seguiva. Un nome di layer e un
/// testo arrivano entrambi all'uscita.
#[test]
fn le_sequenze_unicode_non_valide_rifiutano_e_le_barre_restano() {
    let linea_su_layer = |layer: &str| {
        entita(&format!(
            "0\nLINE\n8\n{layer}\n10\n0\n20\n0\n11\n1\n21\n1\n"
        ))
    };
    letto("controllo", &linea_su_layer("Rep\\U+00E8re"), 1);
    rifiutato("cifre non esadecimali", &linea_su_layer("A\\U+ZZZZ"));
    rifiutato("surrogato", &linea_su_layer("A\\U+D800"));
    rifiutato("sequenza troncata", &linea_su_layer("A\\U+00"));

    let testo = |valore: &str| {
        let dxf = entita(&format!(
            "0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\n{valore}\n"
        ));
        let drawing = Drawing::load(&mut std::io::Cursor::new(dxf)).unwrap();
        let letti: Vec<String> = drawing
            .entities()
            .filter_map(|e| match e.specific {
                EntityType::Text(ref t) => Some(t.value.clone()),
                _ => None,
            })
            .collect();
        letti
    };
    assert_eq!(testo("riga\\P"), ["riga\\P"], "la barra finale resta");
    assert_eq!(
        testo("\\Pab\\U+00E8"),
        ["\\Pab\u{e8}"],
        "e non sposta la sequenza dopo"
    );
}

/// Tre X, tre Y e due Z davano due punti: il terzo spariva.
#[test]
fn le_coordinate_disallineate_di_una_spline_rifiutano_il_documento() {
    let spline = |z: &str| {
        entita(&format!(
            "0\nSPLINE\n8\n0\n70\n8\n71\n2\n72\n6\n73\n3\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n10\n0\n20\n0\n{z}10\n1\n20\n1\n10\n2\n20\n0\n"
        ))
    };
    // I 30 vanno dopo ogni 10/20: qui si scrivono tutti in coda alla prima
    // coppia, il lettore li accoda nell'ordine in cui arrivano.
    letto("controllo", &spline("30\n0\n30\n0\n30\n0\n"), 1);
    rifiutato("due Z per tre punti", &spline("30\n0\n30\n0\n"));
}

/// `NaN` e `inf` passavano il parse dei reali; una normale non finita, o
/// nulla, diventava l'asse Z.
#[test]
fn i_reali_non_finiti_e_le_normali_nulle_rifiutano_il_documento() {
    let cerchio =
        |normale: &str| entita(&format!("0\nCIRCLE\n8\n0\n10\n0\n20\n0\n40\n1\n{normale}"));
    letto("controllo", &cerchio("210\n0\n220\n0\n230\n1\n"), 1);
    rifiutato("normale NaN", &cerchio("210\nNaN\n220\n0\n230\n1\n"));
    rifiutato("normale inf", &cerchio("210\ninf\n220\n0\n230\n1\n"));
    rifiutato("normale nulla", &cerchio("210\n0\n220\n0\n230\n0\n"));
    rifiutato(
        "coordinata infinita",
        &entita("0\nLINE\n10\n0\n20\n0\n11\ninfinity\n21\n1\n"),
    );
}

/// Pesi non finiti, nulli o negativi diventavano 1.0, e un vettore dei nodi
/// sbagliato faceva disegnare la poligonale di controllo al posto della curva.
#[test]
fn i_pesi_e_i_nodi_non_validi_di_una_spline_rifiutano_il_documento() {
    let spline = |nodi: &str, pesi: &str| {
        entita(&format!(
            "0\nSPLINE\n8\n0\n70\n8\n71\n2\n72\n6\n73\n3\n{nodi}{pesi}10\n0\n20\n0\n30\n0\n10\n1\n20\n1\n30\n0\n10\n2\n20\n0\n30\n0\n"
        ))
    };
    let nodi = "40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n";
    letto("controllo", &spline(nodi, ""), 1);
    letto(
        "controllo con pesi",
        &spline(nodi, "41\n1\n41\n2\n41\n1\n"),
        1,
    );
    rifiutato("peso nullo", &spline(nodi, "41\n1\n41\n0\n41\n1\n"));
    rifiutato("peso negativo", &spline(nodi, "41\n1\n41\n-2\n41\n1\n"));
    rifiutato("pesi mancanti", &spline(nodi, "41\n1\n41\n1\n"));
    rifiutato(
        "nodi mancanti",
        &spline("40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n", ""),
    );
}

/// Un fattore di scala nullo diventava 1, e un INSERT con attributi e senza
/// blocco passava con il solo punto timbro.
#[test]
fn un_insert_con_scala_nulla_o_senza_blocco_rifiuta_il_documento() {
    let documento = |scala: &str, nome: &str| {
        format!(
            "0\nSECTION\n2\nBLOCKS\n0\nBLOCK\n2\nB\n10\n0\n20\n0\n{LINEA}0\nENDBLK\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nINSERT\n2\n{nome}\n10\n0\n20\n0\n{scala}0\nENDSEC\n0\nEOF\n"
        )
        .into_bytes()
    };
    letto("controllo", &documento("41\n2\n", "B"), 1);
    rifiutato("scala X nulla", &documento("41\n0\n", "B"));
    let attributo = "66\n1\n0\nATTRIB\n8\n0\n10\n0\n20\n0\n40\n1\n1\nv\n2\nTAG\n0\nSEQEND\n";
    rifiutato("blocco assente con attributi", &{
        let mut d = documento("", "ASSENTE");
        let testo = String::from_utf8(d.clone()).unwrap();
        d = testo
            .replace(
                "10\n0\n20\n0\n0\nENDSEC\n0\nEOF",
                &format!("10\n0\n20\n0\n{attributo}0\nENDSEC\n0\nEOF"),
            )
            .into_bytes();
        d
    });
}

// --- MTEXT: escape in sequenza, frammenti ricomposti, testo intero ----------

/// La colonna `text` di una `RecordBatch` del driver.
fn colonna_testo(batch: &RecordBatch) -> Vec<Option<String>> {
    let indice = batch.schema().index_of("text").unwrap();
    let colonna = batch
        .column(indice)
        .as_any()
        .downcast_ref::<StringArray>()
        .unwrap();
    (0..colonna.len())
        .map(|i| (!colonna.is_null(i)).then(|| colonna.value(i).to_owned()))
        .collect()
}

/// I testi in uscita dai due lettori: completo (`Drawing::load` e
/// `build_batch`) e progressivo (`DxfDriver::open`, il percorso della CLI).
/// `Err(())` se il lettore rifiuta.
/// I testi letti, o `Err(())` se il lettore rifiuta.
type Testi = std::result::Result<Vec<Option<String>>, ()>;

fn testi_dei_due_lettori(dxf: &[u8]) -> (Testi, Testi) {
    let completo = Drawing::load(&mut std::io::Cursor::new(dxf.to_vec()))
        .map_err(|_| ())
        .and_then(|drawing| {
            let crs = ResolvedCrs::new(Some("EPSG:4326".to_owned()), CrsKind::Geographic, None);
            build_batch(&drawing, crs, DxfQuote::predefinite())
                .map(|(batch, _, _)| colonna_testo(&batch))
                .map_err(|_| ())
        });
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mtext.dxf");
    std::fs::write(&path, dxf).unwrap();
    let progressivo = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .map_err(|_| ())
        .and_then(|dataset| {
            let mut reader = dataset
                .open_layer_reader(&plenora_io_core::request::ReadRequest {
                    layer: LayerId(0),
                    projected_fields: None,
                    projection_mode: ProjectionMode::BestEffort,
                    pruning_predicate: None,
                    spatial_pruning_hint: None,
                    scope: ReadScope::Complete,
                    batch_target: BatchTarget::default(),
                    cancellation: CancellationToken::default(),
                })
                .map_err(|_| ())?;
            let mut testi = Vec::new();
            while let Some(batch) = reader.next_batch().map_err(|_| ())? {
                testi.extend(colonna_testo(&batch));
            }
            Ok(testi)
        });
    (completo, progressivo)
}

/// Un MTEXT con i gruppi `3` dati e il gruppo `1` finale.
fn mtext(frammenti: &[&str], finale: &str) -> Vec<u8> {
    let mut corpo = String::from("0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n");
    for frammento in frammenti {
        corpo.push_str("3\n");
        corpo.push_str(frammento);
        corpo.push('\n');
    }
    corpo.push_str("1\n");
    corpo.push_str(finale);
    corpo.push('\n');
    entita(&corpo)
}

fn testo_uguale(nome: &str, dxf: &[u8], atteso: &str) {
    let (completo, progressivo) = testi_dei_due_lettori(dxf);
    let atteso = Ok(vec![Some(atteso.to_owned())]);
    assert_eq!(completo, atteso, "{nome}: lettore completo");
    assert_eq!(progressivo, atteso, "{nome}: lettore progressivo");
}

fn testo_rifiutato(nome: &str, dxf: &[u8]) {
    let (completo, progressivo) = testi_dei_due_lettori(dxf);
    assert!(
        completo.is_err(),
        "{nome}: il lettore completo accetta {completo:?}"
    );
    assert!(
        progressivo.is_err(),
        "{nome}: il lettore progressivo accetta {progressivo:?}"
    );
}

/// `\\` e' la barra letterale di MTEXT: la barra che segue non apre una
/// sequenza. La prima stesura di #32 cercava `\U+` ignorando le barre
/// escapate: `\\U+ZZZZ` veniva rifiutato, e `\\U+0041` diventava barra + `A`.
#[test]
fn una_doppia_barra_in_mtext_non_apre_una_sequenza() {
    testo_uguale("barra + testo", &mtext(&[], "C:\\\\U+ZZZZ"), "C:\\\\U+ZZZZ");
    testo_uguale("barra + cifre", &mtext(&[], "x\\\\U+0041"), "x\\\\U+0041");
    testo_uguale("tre barre", &mtext(&[], "x\\\\\\U+0041"), "x\\\\A");
    testo_uguale("barra finale", &mtext(&[], "fine\\"), "fine\\");
}

/// Un MTEXT lungo: il driver passava a `emit_text` il solo gruppo `1`, cioe'
/// l'ultimo frammento, e il testo in uscita era la coda.
#[test]
fn il_testo_di_un_mtext_lungo_esce_intero() {
    let primo = "a".repeat(250);
    let secondo = "b".repeat(250);
    testo_uguale(
        "tre frammenti",
        &mtext(&[&primo, &secondo], "fine"),
        &format!("{primo}{secondo}fine"),
    );
}

/// Il taglio a 250 caratteri puo' cadere dentro una `\U+XXXX` o una `^x`: la
/// sequenza si decodifica sul testo ricomposto. Una sequenza aperta che il
/// frammento seguente non completa resta un errore, e cosi' una sequenza
/// incompleta in un gruppo che non e' di MTEXT.
#[test]
fn una_sequenza_a_cavallo_dei_frammenti_si_decodifica_ricomposta() {
    testo_uguale(
        "\\U+ dopo 3 cifre",
        &mtext(&["Rep\\U+00"], "E8re"),
        "Rep\u{e8}re",
    );
    testo_uguale(
        "\\U+ dopo il +",
        &mtext(&["Rep\\U+"], "00E8re"),
        "Rep\u{e8}re",
    );
    testo_uguale(
        "dopo la barra",
        &mtext(&["Rep\\"], "U+00E8re"),
        "Rep\u{e8}re",
    );
    testo_uguale(
        "fra due gruppi 3",
        &mtext(&["a\\U", "+00E8", "b"], "c"),
        "a\u{e8}bc",
    );
    testo_uguale("caret", &mtext(&["riga^"], "Jdopo"), "riga\ndopo");
    testo_uguale(
        "barra doppia spezzata",
        &mtext(&["x\\"], "\\U+0041"),
        "x\\\\U+0041",
    );
    testo_rifiutato("non completata", &mtext(&["Rep\\U+00"], "ZZre"));
    testo_rifiutato("seguita da altro", &{
        let mut dxf = String::from_utf8(mtext(&["Rep\\U+00"], "E8")).unwrap();
        dxf = dxf.replace("1\nE8\n", "7\nSTANDARD\n1\nE8\n");
        dxf.into_bytes()
    });
    testo_rifiutato(
        "fuori da MTEXT",
        &entita("0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\nRep\\U+00\n"),
    );
}

/// Spazio bianco in coda a un documento senza `EOF`, e un ingresso fatto di
/// solo spazio bianco: restano un documento e un documento vuoto, e non
/// diventano errori con la distinzione fra riga vuota e fine dell'ingresso.
#[test]
fn lo_spazio_bianco_non_sostituisce_la_struttura_dxf() {
    let mut con_coda = b"0\nSECTION\n2\nENTITIES\n".to_vec();
    con_coda.extend_from_slice(LINEA.as_bytes());
    con_coda.extend_from_slice(b"0\nENDSEC\n\n  \n\t\n");
    assert!(esito_dei_due_lettori(&con_coda).1.is_err());
    assert!(esito_dei_due_lettori(b"  \n\n \t \n").1.is_err());
}

/// GEODATA con punti sorgente e destinazione in numero diverso, e IMAGE con
/// coordinate di ritaglio disallineate (`combine_points_2`): rifiutati invece
/// di essere troncati. GEODATA arriva al driver -- ne risolve il CRS --, IMAGE
/// no, e si prova sul lettore del fork.
#[test]
fn geodata_e_image_disallineati_si_rifiutano() {
    let geodata = |destinazioni: &str| {
        format!(
            "0\nSECTION\n2\nOBJECTS\n0\nGEODATA\n13\n0\n23\n0\n13\n1\n23\n1\n{destinazioni}0\nENDSEC\n0\nSECTION\n2\nENTITIES\n{LINEA}0\nENDSEC\n0\nEOF\n"
        )
        .into_bytes()
    };
    let completo = |dxf: Vec<u8>| Drawing::load(&mut std::io::Cursor::new(dxf)).is_ok();
    assert!(
        completo(geodata("14\n0\n24\n0\n14\n1\n24\n1\n")),
        "controllo"
    );
    rifiutato("GEODATA disallineato", &geodata("14\n0\n24\n0\n"));
    let image = |y: &str| {
        entita(&format!(
            "0\nIMAGE\n8\n0\n10\n0\n20\n0\n14\n0\n24\n0\n14\n1\n{y}"
        ))
    };
    assert!(completo(image("24\n1\n")), "controllo IMAGE");
    assert!(!completo(image("")), "IMAGE con due X e una Y");
}

/// Una SPLINE cubica valida sul percorso 3D: le guardie di
/// `tessellate_spline3` non rifiutano cio' che va letto.
#[test]
fn una_spline_cubica_valida_si_legge() {
    let spline = entita(
        "0\nSPLINE\n8\n0\n70\n8\n71\n3\n72\n8\n73\n4\n40\n0\n40\n0\n40\n0\n40\n0\n40\n1\n40\n1\n40\n1\n40\n1\n10\n0\n20\n0\n30\n0\n10\n1\n20\n2\n30\n1\n10\n2\n20\n2\n30\n2\n10\n3\n20\n0\n30\n3\n",
    );
    letto("cubica 3D", &spline, 1);
}

/// Un DXF binario post-R13: codici da due byte, stringhe terminate da NUL,
/// reali in otto byte little-endian.
fn dxf_binario(coppie: &[(u16, &str)]) -> Vec<u8> {
    let mut byte = b"AutoCAD Binary DXF\r\n\x1a\x00".to_vec();
    for (codice, valore) in coppie {
        byte.extend_from_slice(&codice.to_le_bytes());
        if (10..=59).contains(codice) {
            let reale: f64 = valore.parse().unwrap();
            byte.extend_from_slice(&reale.to_le_bytes());
        } else {
            byte.extend_from_slice(valore.as_bytes());
            byte.push(0);
        }
    }
    byte
}

/// Nel binario il controllo della coda reclamata stava nel solo ramo del
/// testo: un gruppo numerico fra il `3` e il `1` passava, e `3="abc^"`,
/// `40=1.0`, `1="Jdef"` dava `"abc\ndef"`, dove l'ASCII rifiutava.
#[test]
fn una_coda_reclamata_e_interrotta_si_rifiuta_anche_nel_binario() {
    let mtext = |in_mezzo: &[(u16, &'static str)]| {
        let mut coppie: Vec<(u16, &str)> = vec![
            (0, "SECTION"),
            (2, "ENTITIES"),
            (0, "MTEXT"),
            (8, "0"),
            (10, "0"),
            (20, "0"),
            (40, "1"),
            (3, "abc^"),
        ];
        coppie.extend_from_slice(in_mezzo);
        coppie.extend_from_slice(&[(1, "Jdef"), (0, "ENDSEC"), (0, "EOF")]);
        dxf_binario(&coppie)
    };
    testo_uguale("binario, controllo", &mtext(&[]), "abc\ndef");
    testo_rifiutato("binario, reale in mezzo", &mtext(&[(41, "2")]));
    testo_rifiutato(
        "ASCII, reale in mezzo",
        &entita("0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n3\nabc^\n41\n2\n1\nJdef\n"),
    );
}

/// Gruppi `3` senza il gruppo `1` finale davano un testo plausibile e
/// troncato; un `3` dopo il `1` finiva fuori ordine; un secondo `1`
/// sostituiva il primo.
#[test]
fn un_mtext_senza_gruppo_1_finale_si_rifiuta() {
    testo_uguale("controllo, solo 1", &mtext(&[], "abc"), "abc");
    testo_rifiutato(
        "3 senza 1",
        &entita("0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n3\nabc\n"),
    );
    testo_rifiutato(
        "3 dopo 1",
        &entita("0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\nabc\n3\ndef\n"),
    );
    testo_rifiutato(
        "due 1",
        &entita("0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\nabc\n1\ndef\n"),
    );
}

/// A fine ingresso una coda reclamata e' un errore, letterale o no, e anche
/// dopo spazio bianco finale; e l'API progressiva non consegna prima un MTEXT
/// mutilato.
#[test]
fn una_coda_reclamata_alla_fine_dell_ingresso_si_rifiuta_subito() {
    let senza_fine = |coda: &str| {
        format!("0\nSECTION\n2\nENTITIES\n0\nMTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n3\n{coda}\n")
            .into_bytes()
    };
    for (nome, mut dxf) in [
        ("letterale", senza_fine("abc^")),
        ("non letterale", senza_fine("abc\\U+00")),
        ("non letterale e spazi", {
            let mut d = senza_fine("abc\\U+00");
            d.extend_from_slice(b"\n  \n");
            d
        }),
    ] {
        testo_rifiutato(nome, &dxf);
        let mut lettore =
            dxf::DrawingEntityReader::load(std::io::Cursor::new(std::mem::take(&mut dxf))).unwrap();
        assert!(
            lettore.next_entity().is_err(),
            "{nome}: l'API progressiva consegna l'MTEXT prima dell'errore"
        );
    }
}

#[test]
fn row_level_dxf_failure_reports_the_top_level_entity_index() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invalid-row.dxf");
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::ModelPoint(ModelPoint {
        location: DxfPoint::new(1.0, 2.0, 3.0),
        ..Default::default()
    })));
    drawing.add_entity(Entity::new(EntityType::Circle(
        dxf::entities::Circle::default(),
    )));
    let mut file = File::create(&path).unwrap();
    drawing.save(&mut file).unwrap();

    let error = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .unwrap()
        .rifiuto_del_layer(LayerId(0))
        .expect("il CIRCLE degenere deve essere rifiutato");
    let diagnostics = error.row_diagnostics.as_deref().unwrap();
    assert_eq!(diagnostics.examples[0].source_index, 1);
    assert_eq!(diagnostics.counts["dxf.entity_not_representable"], 1);
    assert!(diagnostics.validate().is_ok());
}

#[test]
fn read_limits_are_enforced_before_batch_creation() {
    let mut drawing = Drawing::new();
    drawing.add_entity(Entity::new(EntityType::ModelPoint(ModelPoint {
        location: DxfPoint::new(1.0, 2.0, 3.0),
        ..Default::default()
    })));
    let row_error = build_batch(
        &drawing,
        resolved_wgs84(),
        DxfQuote {
            row_limit: None,
            righe: 0,
            ..DxfQuote::predefinite()
        },
    )
    .unwrap_err();
    assert_eq!(row_error.code, plenora_io_model::IoErrorCode::LimitExceeded);

    let column_error = build_batch(
        &drawing,
        resolved_wgs84(),
        DxfQuote {
            row_limit: None,
            colonne: 3,
            ..DxfQuote::predefinite()
        },
    )
    .unwrap_err();
    assert_eq!(
        column_error.code,
        plenora_io_model::IoErrorCode::LimitExceeded
    );
}

#[test]
fn unsupported_m_is_rejected_before_output_creation() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("m.dxf");
    let mut geometry = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        true,
    );
    geometry.dimensions = CoordinateDimensions::Xym;
    geometry.set_exact_geometry_types(vec![GeometryType::Point]);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            with_geometry_contract_metadata(
                &geometry_field(GEOMETRY, "EPSG:4326").with_nullable(geometry.nullable),
                &geometry,
            ),
        ])));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "m".to_owned(),
            contract: DataContract {
                schema: plenora_io_model::geometry::with_contract_version(schema),
                geometry: Some(geometry),
            },
        }],
    };

    // Il rifiuto deve riguardare M, non una fixture schema/contratto incoerente.
    plan.layers[0].contract.geometries().unwrap();
    let error = DxfDriver
        .create(Sink::Path(output.clone()), &plan, &opzioni_scrittura())
        .err()
        .expect("M non supportato");
    assert_eq!(
        error.capability_reason,
        Some(plenora_io_model::CapabilityReason::CoordinateDimensions)
    );
    assert!(!output.exists());
}

#[test]
fn dxf_conversion_rejects_non_finite_coordinates() {
    for coordinate in [
        WkbCoordinate {
            x: f64::NAN,
            y: 0.0,
            z: None,
            m: None,
        },
        WkbCoordinate {
            x: 0.0,
            y: f64::INFINITY,
            z: None,
            m: None,
        },
        WkbCoordinate {
            x: 0.0,
            y: 0.0,
            z: Some(f64::NEG_INFINITY),
            m: None,
        },
    ] {
        let error = point_entity(&coordinate).unwrap_err();
        assert_eq!(error.category, plenora_io_model::ErrorCategory::DataMapping);
        assert!(error.message.contains("coordinate non finite"));
    }
}

#[test]
fn declared_input_total_enables_dxf_specific_row_diagnostics() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("null.dxf");
    let mut geometry = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        true,
    );
    geometry.set_exact_geometry_types(vec![GeometryType::Point]);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            with_geometry_contract_metadata(
                &geometry_field(GEOMETRY, "EPSG:4326").with_nullable(geometry.nullable),
                &geometry,
            ),
        ])));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "null".to_owned(),
            contract: DataContract {
                schema: schema.clone(),
                geometry: Some(geometry),
            },
        }],
    };
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(BinaryArray::from(vec![None::<&[u8]>]))],
    )
    .unwrap();
    let mut writer = DxfDriver
        .create(Sink::Path(output.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.declare_input_total(LayerId(0), 1).unwrap();

    let error = writer.write(&batch).unwrap_err();
    let diagnostics = error.row_diagnostics.as_deref().unwrap();
    assert_eq!(diagnostics.input_total, Some(1));
    assert_eq!(diagnostics.observed_total, 1);
    assert_eq!(diagnostics.examples[0].source_index, 0);
    assert_eq!(
        diagnostics.counts.get("dxf.null_geometry_unsupported"),
        Some(&1)
    );
    assert!(diagnostics.validate().is_ok());
    assert!(!output.exists());
}

#[test]
fn writer_adapter_attributes_non_finite_dxf_row_and_prevents_publish() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("nan.dxf");
    let mut geometry = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        false,
    );
    geometry.set_exact_geometry_types(vec![GeometryType::Point]);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            with_geometry_contract_metadata(
                &geometry_field(GEOMETRY, "EPSG:4326").with_nullable(geometry.nullable),
                &geometry,
            ),
        ])));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "nan".to_owned(),
            contract: DataContract {
                schema: schema.clone(),
                geometry: Some(geometry),
            },
        }],
    };
    let bytes = encode_wkb(
        &WkbGeometry {
            value: WkbValue::Point(WkbCoordinate {
                x: f64::NAN,
                y: 1.0,
                z: None,
                m: None,
            }),
            dimensions: CoordinateDimensions::Xy,
            srid: None,
        },
        WkbFlavor::Iso,
    )
    .unwrap();
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(BinaryArray::from(vec![Some(bytes.as_slice())]))],
    )
    .unwrap();
    let mut writer = DxfDriver
        .create(Sink::Path(output.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.declare_input_total(LayerId(0), 1).unwrap();

    let error = writer.write(&batch).unwrap_err();
    let diagnostics = error.row_diagnostics.as_deref().unwrap();
    assert_eq!(diagnostics.examples[0].source_index, 0);
    assert_eq!(diagnostics.counts["dxf.non_finite_coordinate"], 1);
    assert!(diagnostics.validate().is_ok());
    assert!(writer.finish().is_err());
    assert!(!output.exists());
}

fn dxf_writer_for_geometry_type(
    output: &std::path::Path,
    geometry_type: GeometryType,
    input_total: u64,
) -> (Box<dyn FormatWriter>, SchemaRef) {
    let mut geometry = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        false,
    );
    geometry.set_exact_geometry_types(vec![geometry_type]);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            with_geometry_contract_metadata(
                &geometry_field(GEOMETRY, "EPSG:4326").with_nullable(geometry.nullable),
                &geometry,
            ),
        ])));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "geometry".to_owned(),
            contract: DataContract {
                schema: schema.clone(),
                geometry: Some(geometry),
            },
        }],
    };
    let mut writer = DxfDriver
        .create(
            Sink::Path(output.to_path_buf()),
            &plan,
            &opzioni_scrittura(),
        )
        .unwrap();
    writer.declare_input_total(LayerId(0), input_total).unwrap();
    (writer, schema)
}

#[test]
fn writer_adapter_rejects_empty_multipart_and_collection_without_publish() {
    let point = || WkbGeometry {
        value: WkbValue::Point(WkbCoordinate {
            x: 1.0,
            y: 2.0,
            z: None,
            m: None,
        }),
        dimensions: CoordinateDimensions::Xy,
        srid: None,
    };
    for (name, geometry_type, valid_value, empty_value) in [
        (
            "multipoint",
            GeometryType::MultiPoint,
            WkbValue::MultiPoint(vec![point()]),
            WkbValue::MultiPoint(Vec::new()),
        ),
        (
            "collection",
            GeometryType::GeometryCollection,
            WkbValue::GeometryCollection(vec![point()]),
            WkbValue::GeometryCollection(Vec::new()),
        ),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join(format!("{name}.dxf"));
        let (mut writer, schema) = dxf_writer_for_geometry_type(&output, geometry_type, 2);
        let valid = wkb(valid_value, CoordinateDimensions::Xy);
        let valid_batch = RecordBatch::try_new(
            schema.clone(),
            vec![Arc::new(BinaryArray::from(vec![Some(valid.as_slice())]))],
        )
        .unwrap();
        writer.write(&valid_batch).unwrap();
        let empty = wkb(empty_value, CoordinateDimensions::Xy);
        let batch = RecordBatch::try_new(
            schema,
            vec![Arc::new(BinaryArray::from(vec![Some(empty.as_slice())]))],
        )
        .unwrap();

        let error = writer.write(&batch).unwrap_err();
        let diagnostics = error.row_diagnostics.as_deref().unwrap();
        assert_eq!(diagnostics.observed_total, 1);
        assert_eq!(diagnostics.examples.len(), 1);
        assert_eq!(diagnostics.examples[0].source_index, 1);
        assert_eq!(diagnostics.counts["dxf.empty_geometry_unsupported"], 1);
        assert_eq!(diagnostics.input_total, Some(2));
        assert_eq!(
            diagnostics
                .write_outcome
                .as_ref()
                .unwrap()
                .certainly_rejected,
            plenora_io_model::KnownOrUnknownCount::Known { value: 1 }
        );
        assert!(diagnostics.validate().is_ok());
        assert!(writer.write(&batch).is_err(), "poison deve essere sticky");
        assert!(writer.finish().is_err());
        assert!(!output.exists());
    }
}

#[test]
fn empty_supported_collections_and_nested_empty_use_the_stable_cause() {
    let empty = DiagnosticCause::DxfEmptyGeometryUnsupported;
    assert_eq!(
        dxf_geometry_rejection_cause(&WkbValue::MultiLineString(Vec::new())),
        Some(empty)
    );
    assert_eq!(
        dxf_geometry_rejection_cause(&WkbValue::MultiPolygon(Vec::new())),
        Some(empty)
    );
    assert_eq!(
        dxf_geometry_rejection_cause(&WkbValue::GeometryCollection(vec![WkbGeometry {
            value: WkbValue::MultiPoint(Vec::new()),
            dimensions: CoordinateDimensions::Xy,
            srid: None,
        }])),
        Some(empty)
    );
    assert_eq!(
        dxf_geometry_rejection_cause(&WkbValue::CompoundCurve(Vec::new())),
        Some(DiagnosticCause::DxfGeometryTypeUnsupported)
    );
}

#[test]
fn non_empty_multipoint_preserves_explosion_fidelity_and_entities() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("multipoint.dxf");
    let (mut writer, schema) = dxf_writer_for_geometry_type(&output, GeometryType::MultiPoint, 1);
    let bytes = wkb(
        WkbValue::MultiPoint(vec![
            WkbGeometry {
                value: WkbValue::Point(WkbCoordinate {
                    x: 1.0,
                    y: 2.0,
                    z: None,
                    m: None,
                }),
                dimensions: CoordinateDimensions::Xy,
                srid: None,
            },
            WkbGeometry {
                value: WkbValue::Point(WkbCoordinate {
                    x: 3.0,
                    y: 4.0,
                    z: None,
                    m: None,
                }),
                dimensions: CoordinateDimensions::Xy,
                srid: None,
            },
        ]),
        CoordinateDimensions::Xy,
    );
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(BinaryArray::from(vec![Some(bytes.as_slice())]))],
    )
    .unwrap();
    writer.write(&batch).unwrap();
    let published = writer.finish().unwrap();
    assert_eq!(published.loss.counts["MultiPoint esploso in entità DXF"], 2);

    let dataset = DxfDriver
        .open(Source::Path(output), opzioni_lettura())
        .unwrap();
    let mut reader = dataset.open_layer_reader(&request()).unwrap();
    assert_eq!(reader.next_batch().unwrap().unwrap().num_rows(), 2);
}

#[test]
fn missing_geometry_contract_is_rejected_before_output_creation() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("missing-crs.dxf");
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "empty".to_owned(),
            contract: DataContract {
                schema: Arc::new(Schema::empty()),
                geometry: None,
            },
        }],
    };
    assert!(DxfDriver
        .create(Sink::Path(output.clone()), &plan, &opzioni_scrittura())
        .is_err());
    assert!(!output.exists());
}

/// Il `decode_wkb` del writer DXF dichiara `Write`, e nient'altro cambia.
///
/// # Perche' lo stato del writer si costruisce a mano
///
/// Perche' `create` lo avvolge con `with_write_validation`, che ispeziona la
/// geometria e registra una **violazione di riga** invece di propagare: per la
/// via normale un WKB illeggibile viene respinto li'. Davanti a questa
/// decodifica ci sono due strati -- la validazione in lettura e quella in
/// scrittura -- e il ramo e' percio' **difensivo**.
///
/// Difensivo non vuol dire esente: se ci si arriva, la fase dev'essere quella
/// in corso. Costruire lo stato come fa `create`, ma senza la guardia, e' il
/// modo di raggiungere il ramo davvero invece di dichiararlo corretto e basta.
#[test]
fn la_decodifica_difensiva_del_writer_dichiara_la_fase_di_scrittura() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("guasto.dxf");
    let mut geometry = GeometryColumnContract::wkb_xy(
        FieldId(0),
        GEOMETRY,
        CrsResolution::resolved(resolved_wgs84()),
        true,
    );
    geometry.set_exact_geometry_types(vec![GeometryType::Point]);
    let schema: SchemaRef =
        plenora_io_model::geometry::with_contract_version(Arc::new(Schema::new(vec![
            with_geometry_contract_metadata(
                &geometry_field(GEOMETRY, "EPSG:4326").with_nullable(geometry.nullable),
                &geometry,
            ),
        ])));
    // Byte order valido, tipo 99 che non esiste.
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(BinaryArray::from(vec![Some(
            &[0x01_u8, 0x63, 0x00, 0x00, 0x00][..],
        )]))],
    )
    .unwrap();

    let mut sotto_prova = DxfWriterState {
        metadata_check: plenora_io_core::property_plan::NativeMetadataCheck::new(
            &WritePlan { layers: Vec::new() },
            &opzioni_scrittura(),
        ),
        drawing: Drawing::new(),
        path: output,
        durable: false,
        loss: LossReport::default(),
        rows: 0,
        input_total: None,
        wkb_limits: WkbLimits::default(),
        max_output_bytes: u64::MAX,
        contesto: opzioni_scrittura().budget().context().clone(),
    };

    let errore = sotto_prova
        .write(&batch)
        .expect_err("un WKB illeggibile non si scrive");

    assert_eq!(
        errore.phase,
        plenora_io_model::ErrorPhase::Write,
        "la scrittura e' in corso: valeva `validate` finche' la fase la          dichiarava l'analizzatore condiviso: {errore}"
    );
    // La correzione riguarda la sola fase: gli altri assi non si muovono.
    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Wkb, "{errore}");
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::DataMapping,
        "{errore}"
    );
    assert_eq!(
        errore.retry,
        plenora_io_model::RetryDisposition::Never,
        "{errore}"
    );
    assert_eq!(
        errore.remote_effect,
        plenora_io_model::RemoteEffect::None,
        "{errore}"
    );
}

/// Lo spool su file rifiuta una cella oltre il tetto, e dichiara la lettura.
///
/// # Quale delle due righe e' in esame
///
/// L'**ispezione**, non la decodifica sotto di essa. `next_row` chiama
/// `inspect_wkb` con gli stessi limiti e solo dopo, se le dimensioni non
/// coincidono, decodifica: un tetto superato ferma percio' l'ispezione, e la
/// decodifica non gira. Correggere la sola decodifica avrebbe lasciato scoperta
/// l'unica delle due che si raggiunge.
///
/// # Perche' la prova e' interna
///
/// Perche' il ramo `File` dello spool si apre oltre i 64 MB, che e' una costante
/// del driver e non un'opzione della riga di comando: dal percorso pubblico
/// servirebbe una fixture di quella misura. `with_memory_limit` esiste per
/// questo, ed e' gia' usata dalla prova sullo spill.
#[test]
fn lo_spool_su_file_dichiara_la_fase_di_lettura_sul_tetto_per_cella() {
    let mut spool = DxfSpoolWriter::with_memory_limit(4096, 1);
    spool
        .push(DxfSpoolRow {
            geometry: Some(WkbGeometry {
                value: WkbValue::Point(WkbCoordinate {
                    x: 1.0,
                    y: 2.0,
                    z: None,
                    m: None,
                }),
                dimensions: CoordinateDimensions::Xy,
                srid: None,
            }),
            layer: Some("layer".to_owned()),
            entity_type: Some("POINT".to_owned()),
            text: None,
        })
        .unwrap();
    let storage = spool.finish().unwrap();
    assert!(
        matches!(storage, DxfSpoolStorage::File(_)),
        "la premessa: il ramo in esame e' quello su file"
    );
    let mut reader = storage.reader().unwrap();

    // Un WKB di Point misura ventuno byte: cinque non bastano.
    let stretti = WkbLimits {
        max_cell_bytes: 5,
        ..WkbLimits::default()
    };
    let Err(errore) = reader.next_row(CoordinateDimensions::Xy, &stretti) else {
        unreachable!("il tetto per cella deve rifiutare");
    };

    assert_eq!(
        errore.phase,
        plenora_io_model::ErrorPhase::Read,
        "lo spool si sta scorrendo: valeva `validate` finche' la fase la          dichiarava l'analizzatore condiviso: {errore}"
    );
    // La correzione riguarda la sola fase: gli altri assi non si muovono.
    assert_eq!(
        errore.code,
        plenora_io_model::IoErrorCode::LimitExceeded,
        "{errore}"
    );
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::ResourceLimit,
        "{errore}"
    );
    assert_eq!(
        errore.retry,
        plenora_io_model::RetryDisposition::Never,
        "{errore}"
    );
    assert_eq!(
        errore.remote_effect,
        plenora_io_model::RemoteEffect::None,
        "{errore}"
    );
}

/// Il caso del soak di `dxf_reader` del 2026-10-08, byte per byte.
///
/// 218 byte che sulla revisione candidata della 4.1.1 finivano in
/// un'allocazione da due gigabyte: un `DATATABLE` con `90` a `-53`, che il
/// lettore upstream convertiva con `as usize` prima di prenotare la tabella
/// intera. Senza la correzione questa prova non fallisce con un'asserzione:
/// esaurisce la memoria. Il seme versionato le sta accanto perche' li' il tetto
/// di libFuzzer (`-rss_limit_mb`) trasforma l'esaurimento in un rosso, e la
/// prova della CLI lo ripete sul binario sotto `ulimit -v`.
#[test]
fn il_caso_del_soak_datatable_ritorna_con_un_errore() {
    let caso = include_bytes!("../../../fuzz/seeds/dxf_reader/datatable-conteggio-negativo.dxf");
    assert_eq!(
        caso.len(),
        218,
        "il seme e' il caso originale, non una riduzione"
    );
    assert!(__fuzz_read_dxf(caso).is_err(), "lettore completo");
    assert!(
        DrawingEntityReader::load(std::io::Cursor::new(caso.to_vec())).is_err(),
        "lettore progressivo"
    );
}

/// Un `DATATABLE` con le coppie date, in un documento ASCII intero.
fn documento_datatable(corpo: &str) -> Vec<u8> {
    format!("0\nSECTION\n2\nOBJECTS\n0\nDATATABLE\n{corpo}0\nENDSEC\n0\nEOF\n").into_bytes()
}

/// I conteggi del `DATATABLE` sono dell'input, e la prenotazione li segue:
/// uno negativo, o un prodotto oltre `MASSIME_CELLE_DATATABLE` (2^20 celle),
/// si rifiuta su entrambi i lettori.
#[test]
fn i_conteggi_del_datatable_non_plausibili_si_rifiutano() {
    let casi = [
        ("colonne negative", "90\n-53\n91\n1\n"),
        ("righe negative", "90\n1\n91\n-1\n"),
        ("oltre il tetto", "90\n2048\n91\n2048\n"),
        ("prodotto enorme", "90\n2147483647\n91\n2147483647\n"),
    ];
    for (nome, corpo) in casi {
        let dxf = documento_datatable(corpo);
        assert!(__fuzz_read_dxf(&dxf).is_err(), "{nome}: lettore completo");
        assert!(
            DrawingEntityReader::load(std::io::Cursor::new(dxf)).is_err(),
            "{nome}: lettore progressivo"
        );
    }
}

/// Il tetto vale su **ciascuna** dimensione, non solo sul prodotto: con una
/// dimensione a zero il prodotto e' zero, e l'altra prenotava miliardi di
/// descrittori `Vec` -- o, con zero righe, `vec![riga; 0]` costruiva comunque
/// la riga da 2^31 - 1 celle prima di ripeterla zero volte. Senza la
/// correzione i due casi con lo zero esauriscono la memoria.
#[test]
fn ciascuna_dimensione_del_datatable_ha_il_suo_tetto() {
    let tetto = 1_usize << 20;
    let casi = [
        (0, 2_147_483_647),
        (2_147_483_647, 0),
        (tetto + 1, 1),
        (1, tetto + 1),
    ];
    for (colonne, righe) in casi {
        let dxf = documento_datatable(&format!("90\n{colonne}\n91\n{righe}\n"));
        assert!(
            __fuzz_read_dxf(&dxf).is_err(),
            "{colonne} colonne per {righe} righe: lettore completo"
        );
        assert!(
            DrawingEntityReader::load(std::io::Cursor::new(dxf)).is_err(),
            "{colonne} colonne per {righe} righe: lettore progressivo"
        );
    }
}

/// Il tetto non rifiuta una tabella che ci sta: 2^20 celle si leggono.
#[test]
fn un_datatable_al_tetto_di_celle_si_legge() {
    let dxf = documento_datatable("90\n1\n91\n1048576\n");
    let letto = Drawing::load(&mut std::io::Cursor::new(dxf)).unwrap();
    let righe: Vec<usize> = letto
        .objects()
        .filter_map(|o| match o.specific {
            ObjectType::DataTable(ref data) => Some(data.values.len()),
            _ => None,
        })
        .collect();
    assert_eq!(righe, [1 << 20]);
}

/// Un valore che non ha una cella -- oltre le righe dichiarate, oltre le
/// colonne, prima di ogni colonna, prima dei conteggi -- e un secondo
/// conteggio sono errori. Upstream scartava il valore in silenzio; il secondo
/// conteggio cambiava le dimensioni dichiarate senza quelle della tabella, e la
/// cella seguente si indicizzava fuori dai suoi `Vec`.
#[test]
fn un_valore_senza_cella_e_un_secondo_conteggio_si_rifiutano() {
    let testa = "90\n1\n91\n1\n92\n93\n2\ncolonna\n";
    let casi = [
        ("riga oltre", format!("{testa}93\n1\n93\n2\n")),
        ("colonna oltre", format!("{testa}93\n1\n92\n93\n93\n2\n")),
        ("secondo 90", format!("{testa}90\n5\n")),
        ("secondo 91", format!("{testa}91\n5\n93\n1\n93\n2\n")),
        (
            "prima di ogni colonna",
            String::from("90\n1\n91\n1\n93\n1\n"),
        ),
        (
            "prima dei conteggi",
            String::from("92\n93\n93\n1\n90\n1\n91\n1\n"),
        ),
    ];
    for (nome, corpo) in casi {
        let dxf = documento_datatable(&corpo);
        assert!(
            Drawing::load(&mut std::io::Cursor::new(dxf)).is_err(),
            "{nome}"
        );
    }
}

/// Scritto dal fork e riletto, un `DATATABLE` torna uguale: ogni `92` apre la
/// colonna seguente, ogni valore la riga seguente, nell'ordine in cui
/// `add_custom_code_pairs` li scrive. Upstream partiva dalla colonna 1 e non
/// avanzava mai di riga: ogni valore sovrascriveva la riga 0, e l'ultima
/// colonna cadeva fuori dalla tabella senza errore.
#[test]
fn un_datatable_scritto_e_riletto_torna_uguale() {
    use dxf::objects::DataTable;
    use dxf::{DataTableValue, Handle};

    let attesa = DataTable {
        column_count: 4,
        row_count: 2,
        name: String::from("tabella"),
        column_names: vec![
            String::from("interi"),
            String::from("testi"),
            String::from("punti"),
            String::from("riferimenti"),
        ],
        values: vec![
            vec![
                Some(DataTableValue::Integer(7)),
                Some(DataTableValue::Str(String::from("uno"))),
                Some(DataTableValue::Point3D(DxfPoint::new(1.0, 2.0, 3.0))),
                Some(DataTableValue::Handle(Handle(0x1A))),
            ],
            vec![
                Some(DataTableValue::Integer(-8)),
                Some(DataTableValue::Str(String::from("due"))),
                Some(DataTableValue::Point3D(DxfPoint::new(4.0, 5.0, 6.0))),
                Some(DataTableValue::Handle(Handle(0x2B))),
            ],
        ],
        ..Default::default()
    };
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2007;
    drawing.add_object(Object::new(ObjectType::DataTable(attesa.clone())));
    let mut byte = Vec::new();
    drawing.save(&mut byte).unwrap();

    let riletto = Drawing::load(&mut std::io::Cursor::new(byte)).unwrap();
    let tabelle: Vec<DataTable> = riletto
        .objects()
        .filter_map(|o| match o.specific {
            ObjectType::DataTable(ref data) => Some(data.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(tabelle, [attesa]);
}

/// Una sezione `THUMBNAILIMAGE` con una bitmap BMP di `lato` per `lato` pixel
/// a 32 bit dichiarati nell'intestazione, e `pixel` byte di dati dopo.
fn documento_con_anteprima(lato: u32, pixel: usize) -> Vec<u8> {
    let mut bmp = Vec::new();
    bmp.extend_from_slice(&40_u32.to_le_bytes()); // BITMAPINFOHEADER
    bmp.extend_from_slice(&lato.to_le_bytes()); // larghezza
    bmp.extend_from_slice(&lato.to_le_bytes()); // altezza
    bmp.extend_from_slice(&1_u16.to_le_bytes()); // piani
    bmp.extend_from_slice(&32_u16.to_le_bytes()); // bit per pixel
    bmp.extend_from_slice(&[0; 24]); // compressione, dimensione, risoluzioni, tavolozza
    bmp.extend(std::iter::repeat_n(0x7F_u8, pixel));
    let esadecimale = bmp.iter().fold(String::new(), |mut testo, b| {
        use std::fmt::Write as _;
        let _ = write!(testo, "{b:02X}");
        testo
    });
    format!(
        "0\nSECTION\n2\nTHUMBNAILIMAGE\n90\n{}\n310\n{esadecimale}\n0\nENDSEC\n0\nEOF\n",
        bmp.len()
    )
    .into_bytes()
}

/// L'intestazione BMP dell'anteprima dichiara le dimensioni, e il
/// decodificatore prenota l'immagine intera prima di leggerne i pixel: la
/// stessa forma del `DATATABLE`. 4096 per 4096 a 32 bit sono 64 MiB chiesti da
/// un centinaio di byte. Il fork porta il tetto a `MASSIMA_MEMORIA_ANTEPRIMA`
/// (16 MiB) e lo applica alle dimensioni dell'intestazione **prima** di
/// chiamare `image`: il rifiuto e' il `ParseError` del fork, non un errore del
/// decodificatore. Senza la correzione la prenotazione avviene (il tetto
/// predefinito di `image` e' 512 MiB) e l'errore arriva dopo, dai pixel che
/// mancano; con i soli `Limits` di `image` il rifiuto dipenderebbe da come il
/// decodificatore li rispetta.
#[test]
fn un_anteprima_oltre_il_tetto_si_rifiuta_prima_di_chiamare_image() {
    for lato in [4096, 65_535] {
        let dxf = documento_con_anteprima(lato, 16);
        let Err(errore) = Drawing::load(&mut std::io::Cursor::new(dxf)) else {
            panic!("un'anteprima di {lato} per {lato} non si legge");
        };
        assert!(
            matches!(errore, dxf::DxfError::ParseError(_)),
            "il rifiuto viene dal fork, prima del decodificatore: {errore:?}"
        );
    }
}

/// Il tetto non rifiuta un'anteprima vera: 2 per 2 pixel si decodificano.
#[test]
fn un_anteprima_piccola_si_decodifica() {
    let dxf = documento_con_anteprima(2, 16);
    let letto = Drawing::load(&mut std::io::Cursor::new(dxf)).unwrap();
    let anteprima = letto.thumbnail.expect("l'anteprima c'e'");
    assert_eq!((anteprima.width(), anteprima.height()), (2, 2));
}

/// Una tabella scritta dal fork e riletta: la stessa, o la scrittura si
/// rifiuta.
fn scrivi_e_rileggi(
    tabella: &dxf::objects::DataTable,
) -> dxf::DxfResult<Vec<dxf::objects::DataTable>> {
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2007;
    drawing.add_object(Object::new(ObjectType::DataTable(tabella.clone())));
    let mut byte = Vec::new();
    drawing.save(&mut byte)?;
    let riletto = Drawing::load(&mut std::io::Cursor::new(byte))?;
    Ok(riletto
        .objects()
        .filter_map(|o| match o.specific {
            ObjectType::DataTable(ref data) => Some(data.clone()),
            _ => None,
        })
        .collect())
}

/// Una tabella completa di due colonne per tre righe, tutti valori.
fn tabella_completa() -> dxf::objects::DataTable {
    use dxf::DataTableValue;

    dxf::objects::DataTable {
        column_count: 2,
        row_count: 3,
        name: String::from("completa"),
        column_names: vec![String::from("interi"), String::from("testi")],
        values: (0..3)
            .map(|riga| {
                vec![
                    Some(DataTableValue::Integer(riga)),
                    Some(DataTableValue::Str(format!("riga {riga}"))),
                ]
            })
            .collect(),
        ..Default::default()
    }
}

/// Una tabella completa -- un nome per colonna, un valore per ogni riga di
/// ogni colonna, un tipo per colonna -- si scrive come dice la specifica e si
/// rilegge uguale.
///
/// Uguale a meno della precisione dei reali: il writer ASCII del fork scrive un
/// `f64` con dodici decimali (`format_f64`), e un `Double` piu' piccolo di
/// 1e-12 si rilegge `0.0`. Questa tabella non ha reali; la garanzia del
/// round-trip e' dichiarata cosi' nel registro del fork.
#[test]
fn un_datatable_completo_torna_uguale() {
    let tabella = tabella_completa();
    let riletta = scrivi_e_rileggi(&tabella).unwrap();
    assert_eq!(riletta, [tabella]);
}

/// Scrive la tabella in un buffer e restituisce l'esito e i byte scritti.
fn scrivi(tabella: dxf::objects::DataTable) -> (dxf::DxfResult<()>, Vec<u8>) {
    let mut drawing = Drawing::new();
    drawing.header.version = AcadVersion::R2007;
    drawing.add_object(Object::new(ObjectType::DataTable(tabella)));
    let mut byte = Vec::new();
    let esito = drawing.save(&mut byte);
    (esito, byte)
}

/// La specifica Autodesk scrive «one value is written for every row in each
/// column», dopo una `92` con il tipo della colonna: non rappresenta una cella
/// vuota, ne' il tipo di una colonna senza valori. Il fork non inventa una
/// rappresentazione che rileggerebbe solo lui: tutto cio' che la specifica
/// non rappresenta si rifiuta in `Drawing::save`, con `WrongItemType`, prima
/// di scrivere -- il buffer resta vuoto -- e senza panico.
///
/// Ogni caso e' costruito perche' scatti **una** guardia di
/// `DataTable::verifica_scrivibile`, con il resto della tabella coerente: e'
/// cio' che rende la prova discriminante, verificato togliendo una guardia
/// alla volta. Le eccezioni sono dette caso per caso.
///
/// Upstream la tabella con colonne e zero righe andava in panico
/// (`values[0]`), la colonna con la prima cella vuota non si scriveva e le
/// seguenti si rileggevano spostate, e un nome mancante indicizzava fuori da
/// `column_names`.
#[test]
fn un_datatable_che_la_specifica_non_rappresenta_si_rifiuta_in_scrittura() {
    use dxf::objects::DataTable;
    use dxf::DataTableValue;

    const TETTO: usize = 1 << 20;
    let base = tabella_completa();
    let con = |modifica: &dyn Fn(&mut DataTable)| {
        let mut tabella = base.clone();
        modifica(&mut tabella);
        tabella
    };
    // Una tabella coerente in tutto tranne le dimensioni dichiarate.
    let piena = |righe: usize, colonne: usize| DataTable {
        column_count: colonne,
        row_count: righe,
        column_names: (0..colonne).map(|c| format!("c{c}")).collect(),
        values: vec![vec![Some(DataTableValue::Integer(1)); colonne]; righe],
        ..Default::default()
    };
    let casi: Vec<(&str, DataTable)> = vec![
        // Colonne senza righe: la colonna non ha un tipo da scrivere.
        (
            "colonne con zero righe",
            con(&|t| {
                t.row_count = 0;
                t.values.clear();
            }),
        ),
        // Le celle vuote, ovunque stiano.
        ("cella vuota in mezzo", con(&|t| t.values[1][0] = None)),
        ("cella vuota in coda", con(&|t| t.values[2][1] = None)),
        (
            "colonna tutta vuota",
            con(&|t| t.values.iter_mut().for_each(|riga| riga[1] = None)),
        ),
        // I nomi, uno per colonna.
        (
            "meno nomi che colonne",
            con(&|t| t.column_names.truncate(1)),
        ),
        (
            "piu' nomi che colonne",
            con(&|t| t.column_names.push(String::from("in piu'"))),
        ),
        // Un tipo per colonna.
        (
            "tipi diversi nella stessa colonna",
            con(&|t| t.values[1][0] = Some(DataTableValue::Double(1.5))),
        ),
        // Le righe di `values` contro `row_count`: il controllo delle celle
        // scorre `values`, quindi non le vede.
        ("righe dichiarate senza valori", con(&|t| t.values.clear())),
        (
            "piu' righe di quelle dichiarate",
            con(&|t| {
                t.values.push(vec![
                    Some(DataTableValue::Integer(9)),
                    Some(DataTableValue::Str(String::from("x"))),
                ]);
            }),
        ),
        // La lunghezza di una riga contro `column_count`. Piu' lunga: il
        // controllo delle celle guarda solo le colonne dichiarate, quindi solo
        // questa guardia la vede. Piu' corta: la vedono anche le celle (manca
        // una cella), e il caso resta qui per il messaggio, non per la
        // discriminazione.
        (
            "riga piu' lunga delle colonne",
            con(&|t| t.values[0].push(Some(DataTableValue::Integer(9)))),
        ),
        (
            "riga piu' corta delle colonne",
            con(&|t| t.values[0].truncate(1)),
        ),
        // Il tetto della lettura: chi non si rileggerebbe non si scrive.
        // Righe oltre il tetto con zero colonne: il prodotto e' zero, e solo
        // il tetto sulle righe la ferma.
        (
            "righe oltre il tetto",
            DataTable {
                column_count: 0,
                row_count: TETTO + 1,
                values: vec![vec![]; TETTO + 1],
                ..Default::default()
            },
        ),
        // Righe e colonne ciascuna ammessa, prodotto oltre: solo il tetto sul
        // prodotto la ferma.
        ("prodotto oltre il tetto", piena(1025, 1024)),
        // Colonne oltre il tetto con una riga: la ferma anche il tetto sul
        // prodotto, perche' con almeno una riga il prodotto supera il tetto
        // quando lo superano le colonne, e con zero righe la ferma la regola
        // delle colonne senza righe. Il tetto sulle sole colonne non e'
        // distinguibile in scrittura; in lettura lo e', e lo prova
        // `ciascuna_dimensione_del_datatable_ha_il_suo_tetto`. Lo stesso vale
        // per il controllo su `i32`: il tetto, 2^20, sta sotto `i32::MAX`.
        ("colonne oltre il tetto", piena(1, TETTO + 1)),
    ];
    for (nome, tabella) in casi {
        let (esito, byte) = scrivi(tabella);
        assert!(
            matches!(esito, Err(dxf::DxfError::WrongItemType)),
            "{nome}: {esito:?}"
        );
        assert!(
            byte.is_empty(),
            "{nome}: nessun byte prima del rifiuto, trovati {}",
            byte.len()
        );
    }
}

/// (d) Una definizione WKT del `GEODATA` passa dalla regola unica del modello,
/// la stessa del `.prj`. Su a651844 contavano solo gli `EPSG` di radice con la
/// parola della grammatica, e `--assume-crs EPSG:4326` passava sopra un `ID`
/// in un WKT 1, un'autorita' ESRI, un `BOUNDCRS`, un `AUTHORITY` in un WKT 2;
/// un WKT malformato era «senza autorita'» e l'opzione lo nominava.
#[test]
fn il_wkt_del_geodata_segue_la_regola_unica() {
    let rifiutati = [
        r#"PROJCS["x",GEOGCS["y"],PROJECTION["Transverse_Mercator"],UNIT["metre",1],ID["EPSG",3003]]"#,
        r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433],AUTHORITY["ESRI","104000"]]"#,
        r#"BOUNDCRS[SOURCECRS[GEOGCRS["a",ID["EPSG",4265]]],TARGETCRS[GEOGCRS["b",ID["EPSG",4326]]]]"#,
        r#"boundcrs [SOURCECRS[GEOGCRS["a"]],TARGETCRS[GEOGCRS["b"]]]"#,
        r#"PROJCRS["x",AUTHORITY["EPSG","3003"]]"#,
        r#"PROJCS["x",AUTHORITY["EPSG","3003"],ID["EPSG",3004]]"#,
        r#"PROJCS["x",ID[EPSG,3003]]"#,
        r#"GEOGCS["WGS 84",DATUM["WGS_1984"]"#,
        r#"GEOGCS["WGS 84",DATUM["WGS_1984"]] coda"#,
    ];
    for definizione in rifiutati {
        let opzioni = opzioni_lettura().with_assume_crs("EPSG:4326");
        match resolve_dxf_crs(&con_geodata(definizione), &opzioni) {
            Ok(crs) => panic!("{definizione}: accettato come {:?}", crs.id),
            Err(errore) => {
                assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);
                assert!(!errore.message.contains("4326"), "{}", errore.message);
            }
        }
    }
    // La forma ESRI di WGS 84 senza autorita' e' `EPSG:4326` come nel `.prj`,
    // e con l'opzione ammette solo i due nomi di WGS 84.
    let esri = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#;
    let dedotto = resolve_dxf_crs(&con_geodata(esri), &opzioni_lettura()).unwrap();
    assert_eq!(dedotto.id.as_deref(), Some("EPSG:4326"));
    let nominato = resolve_dxf_crs(
        &con_geodata(esri),
        &opzioni_lettura().with_assume_crs("OGC:CRS84"),
    )
    .unwrap();
    assert_eq!(nominato.id.as_deref(), Some("OGC:CRS84"));
    assert!(resolve_dxf_crs(
        &con_geodata(esri),
        &opzioni_lettura().with_assume_crs("EPSG:3003")
    )
    .is_err());
    // Un `ID` in un WKT 1 dichiara anche senza opzione, con la grafia del file
    // quando l'opzione concorda.
    let id_wkt1 = r#"PROJCS["x",GEOGCS["y"],ID["epsg",3003]]"#;
    let dichiarato = resolve_dxf_crs(&con_geodata(id_wkt1), &opzioni_lettura()).unwrap();
    assert_eq!(dichiarato.id.as_deref(), Some("EPSG:3003"));
    let concorde = resolve_dxf_crs(
        &con_geodata(id_wkt1),
        &opzioni_lettura().with_assume_crs("EPSG:3003"),
    )
    .unwrap();
    assert_eq!(concorde.id.as_deref(), Some("epsg:3003"));
}

/// Il genere del CRS di un `GEODATA` WKT viene dalla parola della radice: su
/// c0e84cb `PROJECTEDCRS[` usciva geografico per il `BASEGEOGCRS[` annidato,
/// `lon_lat` su dati UTM, e la conversione in IPC lo scriveva.
#[test]
fn il_genere_del_geodata_viene_dalla_radice() {
    use plenora_io_model::crs::{AxisOrder, CrsKind};
    let utm = |parola: &str| {
        format!(
            r#"{parola}["WGS 84 / UTM zone 32N",BASEGEOGCRS["WGS 84",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563]]],CONVERSION["UTM zone 32N",METHOD["Transverse Mercator"]],CS[Cartesian,2],AXIS["easting",east],AXIS["northing",north],LENGTHUNIT["metre",1],ID["EPSG",32632]]"#
        )
    };
    for parola in ["PROJECTEDCRS", "projcrs ", "PROJCRS"] {
        let crs = match resolve_dxf_crs(&con_geodata(&utm(parola)), &opzioni_lettura()) {
            Ok(crs) => crs,
            Err(errore) => panic!("{parola}: {errore}"),
        };
        assert_eq!(crs.id.as_deref(), Some("EPSG:32632"), "{parola}");
        assert_eq!(
            (crs.kind, crs.axis_order),
            (CrsKind::Projected, AxisOrder::EastingNorthing),
            "{parola}"
        );
    }
    // Un `GEODCRS` senza `CS[ellipsoidal,...]` e' geocentrico, non geografico.
    let geocentrico = r#"GEODCRS["WGS 84 (geocentrico)",DATUM["World Geodetic System 1984",ELLIPSOID["WGS 84",6378137,298.257223563]],CS[Cartesian,3],AXIS["X",geocentricX],AXIS["Y",geocentricY],AXIS["Z",geocentricZ],LENGTHUNIT["metre",1],ID["EPSG",4978]]"#;
    let crs = resolve_dxf_crs(&con_geodata(geocentrico), &opzioni_lettura()).unwrap();
    assert_eq!(
        (crs.kind, crs.axis_order),
        (CrsKind::Unknown, AxisOrder::Unknown)
    );
}

/// Un `GEODATA` che non e' ne' un WKT ben formato ne' una forma testuale
/// riconosciuta non si nomina con l'opzione, e senza resta non risolto. Su
/// c0e84cb l'opzione nominava qualunque testo, e il testo usciva come
/// definizione `wkt`: convertito in `GeoParquet` diventava `OGC:CRS84` su dati
/// UTM. Le forme riconosciute danno l'identificatore e nessuna definizione.
#[test]
fn un_geodata_non_riconosciuto_non_si_nomina() {
    let wkt =
        r#"PROJCS["UTM 32N",GEOGCS["WGS 84"],PROJECTION["Transverse_Mercator"],UNIT["metre",1]]"#;
    let non_riconosciuti = [
        format!("\u{200b}{wkt}"),
        format!("\"{wkt}\""),
        format!("1{wkt}"),
        "<Dictionary><CoordinateSystem/></Dictionary>".to_owned(),
        "OGC:CRS84 approssimato".to_owned(),
    ];
    for definizione in &non_riconosciuti {
        let errore = resolve_dxf_crs(
            &con_geodata(definizione),
            &opzioni_lettura().with_assume_crs("OGC:CRS84"),
        )
        .expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::Crs,
            "{definizione}"
        );
        let errore =
            resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()).expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::CrsUnresolved,
            "{definizione}"
        );
    }
    let xml = r#"<Dictionary><Alias id="3003" type="CoordinateSystem"><Authority>EPSG</Authority></Alias></Dictionary>"#;
    for (definizione, atteso) in [
        ("EPSG:3003", "EPSG:3003"),
        ("urn:ogc:def:crs:EPSG::3003", "EPSG:3003"),
        (" ogc:crs84 ", "OGC:CRS84"),
        (xml, "EPSG:3003"),
    ] {
        let crs = match resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()) {
            Ok(crs) => crs,
            Err(errore) => panic!("{definizione}: {errore}"),
        };
        assert_eq!(crs.id.as_deref(), Some(atteso), "{definizione}");
        assert_eq!(crs.definition, None, "{definizione}");
        assert_eq!(crs.definition_format, None, "{definizione}");
    }
}

/// Un identificatore che il bordo sa geografico, nominato su un `PROJCS`
/// anonimo, e' un rifiuto: su c0e84cb usciva `EPSG:4326`, `lon_lat`.
#[test]
fn assume_crs_geografico_su_un_proiettato_anonimo_e_rifiutato() {
    let anonimo = r#"PROJCS["UTM 32N",GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]],PROJECTION["Transverse_Mercator"],UNIT["metre",1]]"#;
    for assunto in ["EPSG:4326", "OGC:CRS84"] {
        let errore = resolve_dxf_crs(
            &con_geodata(anonimo),
            &opzioni_lettura().with_assume_crs(assunto),
        )
        .expect_err(assunto);
        assert_eq!(errore.code, plenora_io_model::IoErrorCode::Crs);
        assert_eq!(errore.driver.as_deref(), Some("dxf"));
    }
}

/// La definizione del `GEODATA` ha lo stesso tetto del `.prj`.
#[test]
fn una_definizione_del_geodata_oltre_il_tetto_e_un_limite() {
    // Una forma testuale si misura senza gli spazi ai bordi, che non entrano
    // in una definizione; un WKT si misura com'e', perche' dalla rilettura 12
    // entra nel contratto tale e quale, spazi compresi.
    let definizione = format!("EPSG:3003{}", " ".repeat(1 << 20));
    let wkt = format!(
        r#"GEOGCS["{}",AUTHORITY["EPSG","4326"]]"#,
        "x".repeat(1 << 20)
    );
    let wkt_con_spazi = format!(
        r#"GEOGCS["WGS 84",AUTHORITY["EPSG","4326"]]{}"#,
        " ".repeat(1 << 20)
    );
    assert!(resolve_dxf_crs(&con_geodata(&definizione), &opzioni_lettura()).is_ok());
    for testo in [wkt, wkt_con_spazi] {
        let errore = resolve_dxf_crs(&con_geodata(&testo), &opzioni_lettura()).unwrap_err();
        assert_eq!(errore.code, plenora_io_model::IoErrorCode::LimitExceeded);
    }
}

/// Rilettura 9, punto 4: il tipo di un alias si legge come attributo, con gli
/// spazi attorno a `=` e le due virgolette. Su b4d8064 `type = "Datum"` non era
/// `TYPE="`, e l'alias del datum 6326 usciva come il CRS `EPSG:6326`.
#[test]
fn il_tipo_dell_alias_si_legge_come_attributo() {
    let non_del_sistema = [
        r#"<Dictionary><Alias id="6326" type = "Datum"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        r"<Dictionary><Alias id='6326' type='Datum'><Namespace>EPSG Code</Namespace></Alias></Dictionary>",
        r#"<Dictionary><Alias id="7030"	type	=	"Ellipsoid"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        // Senza `type` l'alias non dice che cosa nomina.
        r#"<Dictionary><Alias id="3003"><Namespace>EPSG Code</Namespace></Alias><Alias id="4326"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        // `<Aliases>` e' un altro elemento.
        r#"<Dictionary><Aliases id="3003" type="CoordinateSystem">EPSG</Aliases></Dictionary>"#,
    ];
    for definizione in non_del_sistema {
        let errore =
            resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()).expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::CrsUnresolved,
            "{definizione}"
        );
        let errore = resolve_dxf_crs(
            &con_geodata(definizione),
            &opzioni_lettura().with_assume_crs("EPSG:6326"),
        )
        .expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::Crs,
            "{definizione}"
        );
    }
    // Il datum accanto al sistema di coordinate, con gli spazi: conta il secondo.
    let concorde = r#"<Dictionary><Alias id="6326" type = "Datum"><Namespace>EPSG Code</Namespace></Alias><Alias id = "4326" type = "CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#;
    let crs = resolve_dxf_crs(&con_geodata(concorde), &opzioni_lettura()).unwrap();
    assert_eq!(crs.id.as_deref(), Some("EPSG:4326"));
    // Un tag che non si legge non dice che cosa dichiara: `crs`.
    for illeggibile in [
        r#"<Dictionary><Alias id="4326" type="CoordinateSystem><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        r#"<Dictionary><Alias id="4326" type="Datum" type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
        r#"<Dictionary><Alias id=4326 type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#,
    ] {
        let errore =
            resolve_dxf_crs(&con_geodata(illeggibile), &opzioni_lettura()).expect_err(illeggibile);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::Crs,
            "{illeggibile}"
        );
    }
}

/// Rilettura 9, punto 5: un codice EPSG testuale non canonico segue la regola
/// del WKT. Senza opzione non si risolve; con l'opzione uguale come testo vale
/// la grafia del file, diversa e' `crs`. Su b4d8064 `EPSG:032632` usciva
/// risolto cosi' com'era.
#[test]
fn un_codice_testuale_non_canonico_segue_la_regola_del_wkt() {
    let alias = r#"<Dictionary><Alias id="032632" type="CoordinateSystem"><Namespace>EPSG Code</Namespace></Alias></Dictionary>"#;
    for definizione in ["EPSG:032632", "urn:ogc:def:crs:EPSG::032632", alias] {
        let errore =
            resolve_dxf_crs(&con_geodata(definizione), &opzioni_lettura()).expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::IoErrorCode::CrsUnresolved,
            "{definizione}"
        );
        let crs = match resolve_dxf_crs(
            &con_geodata(definizione),
            &opzioni_lettura().with_assume_crs("epsg:032632"),
        ) {
            Ok(crs) => crs,
            Err(errore) => panic!("{definizione}: {errore}"),
        };
        assert_eq!(crs.id.as_deref(), Some("EPSG:032632"), "{definizione}");
        let errore = resolve_dxf_crs(
            &con_geodata(definizione),
            &opzioni_lettura().with_assume_crs("EPSG:32632"),
        )
        .expect_err(definizione);
        assert_eq!(
            errore.code,
            plenora_io_model::error_table::Situation::ContradictedCrs
                .rule()
                .code,
            "{definizione}"
        );
    }
    // `EPSG:0` e' canonico.
    let crs = resolve_dxf_crs(&con_geodata("EPSG:0"), &opzioni_lettura()).unwrap();
    assert_eq!(crs.id.as_deref(), Some("EPSG:0"));
}

/// Rilettura 9, punti 1 e 7 nel DXF: un `LOCAL_CS` anonimo con
/// `--assume-crs EPSG:4326` e' `crs`; un BOM iniziale del `GEODATA` si toglie.
#[test]
fn geodata_local_cs_e_bom() {
    let locale =
        r#"LOCAL_CS["site",LOCAL_DATUM["d",0],UNIT["metre",1],AXIS["X",EAST],AXIS["Y",NORTH]]"#;
    let errore = resolve_dxf_crs(
        &con_geodata(locale),
        &opzioni_lettura().with_assume_crs("EPSG:4326"),
    )
    .expect_err("EPSG:4326 su un LOCAL_CS");
    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Crs);
    let crs = resolve_dxf_crs(
        &con_geodata(&format!("\u{feff}{WGS84_ESRI_WKT}")),
        &opzioni_lettura(),
    )
    .unwrap();
    assert_eq!(crs.id.as_deref(), Some("EPSG:4326"));
    assert!(!crs.definition.unwrap().starts_with('\u{feff}'));
}

/// Rilettura 10, punto 5: due `GEODATA` con la stessa definizione, uno con il
/// BOM iniziale e uno senza, non sono un conflitto. Il confronto avveniva prima
/// di togliere il BOM. Un secondo BOM resta, e la definizione resta malformata.
#[test]
fn due_geodata_uguali_a_meno_del_bom_concordano() {
    let mut drawing = Drawing::new();
    for definizione in [
        format!("\u{feff}{WGS84_ESRI_WKT}"),
        WGS84_ESRI_WKT.to_owned(),
    ] {
        drawing.add_object(Object::new(ObjectType::GeoData(GeoData {
            coordinate_system_definition: definizione,
            ..Default::default()
        })));
    }
    let crs = resolve_dxf_crs(&drawing, &opzioni_lettura()).expect("le due definizioni concordano");
    assert_eq!(crs.id.as_deref(), Some("EPSG:4326"));
    assert!(!crs.definition.unwrap().starts_with('\u{feff}'));

    resolve_dxf_crs(
        &con_geodata(&format!("\u{feff}\u{feff}{WGS84_ESRI_WKT}")),
        &opzioni_lettura(),
    )
    .expect_err("un secondo BOM non si toglie");
}

mod tempo_remoto;

#[test]
fn inspect_e_streaming_contano_le_aperture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aperto.dxf");
    std::fs::write(&path, entita(LINEA)).unwrap();
    let dataset = DxfDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_assume_crs("EPSG:4326"),
        )
        .unwrap();
    let count = || {
        APERTURE
            .lock()
            .unwrap()
            .iter()
            .filter(|p| {
                p.file_name().is_some_and(|n| dir.path().join(n).exists())
                    && p.parent().and_then(|p| p.canonicalize().ok())
                        == dir.path().canonicalize().ok()
            })
            .count()
    };
    assert_eq!(count(), 1);
    let mut reader = dataset
        .open_layer_reader(&plenora_io_core::ReadRequest {
            layer: dataset.layers()[0].id,
            projected_fields: None,
            projection_mode: plenora_io_core::ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: plenora_io_core::ReadScope::Complete,
            batch_target: plenora_io_core::BatchTarget::default(),
            cancellation: plenora_io_model::CancellationToken::default(),
        })
        .unwrap();
    while reader.next_batch().unwrap().is_some() {}
    assert_eq!(count(), 1);
}

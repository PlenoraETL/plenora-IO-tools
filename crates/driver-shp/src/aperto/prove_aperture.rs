use super::*;
use crate::{FormatDriver, ShpDriver, Source, WGS84_WKT};
use shapefile::dbase::{Record, TableWriterBuilder};

#[test]
fn inspect_e_streaming_aprono_i_cinque_membri_una_volta() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cinque.shp");
    let mut writer = shapefile::Writer::from_path(&path, TableWriterBuilder::new()).unwrap();
    writer
        .write_shape_and_record(&shapefile::Point::new(1.0, 2.0), &Record::default())
        .unwrap();
    drop(writer);
    std::fs::write(path.with_extension("prj"), WGS84_WKT).unwrap();
    std::fs::write(path.with_extension("cpg"), "UTF-8").unwrap();
    let dataset = ShpDriver
        .open(
            Source::Path(path),
            ReadOptions::from_read_parts(
                plenora_io_model::budget::PipelineBudget::builder()
                    .build()
                    .unwrap()
                    .into_read_parts(),
            ),
        )
        .unwrap();
    let opened = APERTURE
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.parent() == Some(dir.path()))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(opened.len(), 5, "{opened:?}");
    assert_eq!(
        opened
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        5
    );
    let mut reader = dataset
        .open_layer_reader(&plenora_io_core::ReadRequest {
            layer: crate::LayerId(0),
            projected_fields: None,
            projection_mode: crate::ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: crate::ReadScope::Complete,
            batch_target: crate::BatchTarget::default(),
            cancellation: plenora_io_model::CancellationToken::default(),
        })
        .unwrap();
    while reader.next_batch().unwrap().is_some() {}
    assert_eq!(
        APERTURE
            .lock()
            .unwrap()
            .iter()
            .filter(|path| path.parent() == Some(dir.path()))
            .count(),
        5
    );
}

#[test]
fn anche_le_proposte_di_codifica_non_riaprono_i_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codifica.shp");
    let table = TableWriterBuilder::new().add_character_field("nome".try_into().unwrap(), 1);
    let mut writer = shapefile::Writer::from_path(&path, table).unwrap();
    let mut record = Record::default();
    record.insert(
        "nome".to_owned(),
        shapefile::dbase::FieldValue::Character(Some("x".to_owned())),
    );
    writer
        .write_shape_and_record(&shapefile::Point::new(1.0, 2.0), &record)
        .unwrap();
    drop(writer);
    std::fs::write(path.with_extension("prj"), WGS84_WKT).unwrap();
    std::fs::write(path.with_extension("cpg"), "1252").unwrap();
    let mut bytes = std::fs::read(path.with_extension("dbf")).unwrap();
    let start = usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    bytes[29] = 0;
    bytes[start + 1] = 0xe9;
    std::fs::write(path.with_extension("dbf"), bytes).unwrap();
    let mut opts = ReadOptions::from_read_parts(
        plenora_io_model::budget::PipelineBudget::builder()
            .build()
            .unwrap()
            .into_read_parts(),
    );
    opts.format_options
        .insert("encoding".to_owned(), "utf-8".to_owned());
    let dataset = ShpDriver.open(Source::Path(path), opts).unwrap();
    assert!(dataset.rifiuto_del_layer(crate::LayerId(0)).is_some());
    assert!(dataset
        .proposte(crate::LayerId(0))
        .dbf_encoding
        .iter()
        .any(|p| p.encoding == "windows-1252"
            && matches!(
                p.reason,
                plenora_io_model::proposte::RagioneCodifica::Declared
            )));
    let opened = APERTURE
        .lock()
        .unwrap()
        .iter()
        .filter(|path| path.parent() == Some(dir.path()))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(opened.len(), 5, "{opened:?}");
    assert_eq!(
        opened
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        5
    );
}

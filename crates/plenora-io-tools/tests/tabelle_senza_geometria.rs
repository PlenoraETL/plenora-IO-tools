use std::{fs::File, path::Path, process::Command, sync::Arc};

use arrow_array::{Int64Array, RecordBatch, StringArray};
use arrow_schema::{DataType, Field, Schema};
use serde_json::Value;

fn cli(dir: &Path, args: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_plenora-io"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let doc: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.success(), success, "{args:?}: {doc}");
    doc
}

fn read_batch(path: &Path) -> RecordBatch {
    arrow_ipc::reader::FileReader::try_new(File::open(path).unwrap(), None)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
}

#[test]
#[allow(clippy::too_many_lines)] // Matrice unica: capability, rifiuto o rilettura per ogni descrittore.
fn ogni_descrittore_scrive_tabella_o_rifiuta_la_capability() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("tabella.csv"),
        "nome,valore\nAlfa,10\nBeta,20\n",
    )
    .unwrap();
    cli(
        dir.path(),
        &["read", "tabella.csv", "--output", "tabella.arrow"],
        true,
    );
    let registry = plenora_io_tools::driver_registry();
    assert_eq!(registry.descriptors().len(), 10);
    for descriptor in registry.descriptors() {
        let id = descriptor.id();
        let caps = descriptor.write_capabilities().unwrap();
        assert_eq!(
            caps.requires_geometry,
            !["geoparquet", "gpkg", "xls", "csv", "ipc"].contains(&id)
        );
        let batch = read_batch(&dir.path().join("tabella.arrow"));
        let plan = plenora_io_core::WritePlan {
            layers: vec![plenora_io_core::WriteLayer {
                name: "tabella".to_owned(),
                contract: plenora_io_model::contract::DataContract::new(batch.schema(), None),
            }],
        };
        let checked = plenora_io_core::validate_write(
            descriptor,
            &plan,
            100,
            &std::collections::BTreeMap::new(),
        );
        if caps.requires_geometry {
            assert_eq!(
                checked.unwrap_err().capability_reason,
                Some(plenora_io_model::CapabilityReason::GeometryNotSupported)
            );
        } else {
            checked.unwrap();
        }
        let extension = match id {
            "geoparquet" => "parquet",
            "xls" => "xlsx",
            "ipc" => "arrow",
            "shp" => "shp.d",
            "filegdb" => "gdb",
            other => other,
        };
        let output = format!("out.{extension}");
        let doc = cli(
            dir.path(),
            &["write", "tabella.arrow", &output, "--to", id],
            !caps.requires_geometry,
        );
        if caps.requires_geometry {
            assert!(!dir.path().join(&output).exists());
            assert_eq!(doc["error"]["category"], "unsupported");
            assert_eq!(doc["error"]["phase"], "write");
            if id != "filegdb" || cfg!(feature = "gdal-backend") {
                assert_eq!(
                    doc["error"]["details"]["capability_reason"],
                    "geometry_not_supported"
                );
            } else {
                assert!(doc["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("gdal-backend"));
            }
        } else {
            let delivered = format!("{id}-riletto.arrow");
            cli(dir.path(), &["read", &output, "--output", &delivered], true);
            let batch = read_batch(&dir.path().join(delivered));
            assert_eq!(batch.num_rows(), 2, "{id}");
            assert_eq!(
                batch.num_columns(),
                if id == "gpkg" { 3 } else { 2 },
                "{id}"
            );
            assert_eq!(
                batch.column_by_name("nome").unwrap(),
                read_batch(&dir.path().join("tabella.arrow"))
                    .column_by_name("nome")
                    .unwrap()
            );
            assert!(batch
                .schema()
                .fields()
                .iter()
                .all(|f| !plenora_io_model::geometry::is_geometry_field(f)));
            if id == "gpkg" {
                let conn = rusqlite::Connection::open(dir.path().join(&output)).unwrap();
                let kind: String = conn
                    .query_row("SELECT data_type FROM gpkg_contents", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(kind, "attributes");
                let count: i64 = conn
                    .query_row("SELECT count(*) FROM gpkg_geometry_columns", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(count, 0);
            }
        }
    }
}

#[test]
fn esempio_documentato_csv_parquet_csv_con_tipi_e_null() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("tabella.csv"),
        "nome,valore\nAlfa,10\nBeta,\n,20\n",
    )
    .unwrap();
    cli(
        dir.path(),
        &["read", "tabella.csv", "--output", "tabella.arrow"],
        true,
    );
    cli(
        dir.path(),
        &[
            "write",
            "tabella.arrow",
            "tabella.parquet",
            "--to",
            "geoparquet",
        ],
        true,
    );
    cli(
        dir.path(),
        &["read", "tabella.parquet", "--output", "riletta.arrow"],
        true,
    );
    cli(
        dir.path(),
        &[
            "convert",
            "tabella.parquet",
            "ritorno.csv",
            "--from",
            "geoparquet",
            "--to",
            "csv",
        ],
        true,
    );
    cli(
        dir.path(),
        &["read", "ritorno.csv", "--output", "ritorno.arrow"],
        true,
    );
    let original = read_batch(&dir.path().join("tabella.arrow"));
    assert_eq!(original.schema().field(0).data_type(), &DataType::Utf8);
    assert_eq!(original.schema().field(1).data_type(), &DataType::Int64);
    assert_eq!(original.column(0).null_count(), 1);
    assert_eq!(original.column(1).null_count(), 1);
    for path in ["riletta.arrow", "ritorno.arrow"] {
        let actual = read_batch(&dir.path().join(path));
        assert_eq!(original.columns(), actual.columns());
    }
    let parquet = parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(
        File::open(dir.path().join("tabella.parquet")).unwrap(),
    )
    .unwrap();
    assert!(!parquet.schema().metadata().contains_key("geo"));
    assert!(parquet
        .metadata()
        .file_metadata()
        .key_value_metadata()
        .unwrap()
        .iter()
        .all(|kv| kv.key != "geo"));
    assert_eq!(parquet.schema().fields().len(), 2);
}

#[test]
fn parquet_nativo_e_gpkg_attributes_senza_metadati_geometrici() {
    let dir = tempfile::tempdir().unwrap();
    let schema = Arc::new(Schema::new(vec![
        Field::new("geometry", DataType::Utf8, true),
        Field::new("valore", DataType::Int64, true),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(StringArray::from(vec![Some("Alfa"), None])),
            Arc::new(Int64Array::from(vec![None, Some(20)])),
        ],
    )
    .unwrap();
    let mut writer = parquet::arrow::ArrowWriter::try_new(
        File::create(dir.path().join("nativo.parquet")).unwrap(),
        schema,
        None,
    )
    .unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    cli(
        dir.path(),
        &["read", "nativo.parquet", "--output", "nativo.arrow"],
        true,
    );
    assert_eq!(
        read_batch(&dir.path().join("nativo.arrow")).columns(),
        batch.columns()
    );
    let conn = rusqlite::Connection::open(dir.path().join("nativo.gpkg")).unwrap();
    conn.execute_batch("PRAGMA application_id=1196444487; PRAGMA user_version=10300;
        CREATE TABLE gpkg_spatial_ref_sys(srs_id INTEGER PRIMARY KEY,definition TEXT);
        CREATE TABLE gpkg_contents(table_name TEXT,data_type TEXT,srs_id INTEGER,identifier TEXT,description TEXT);
        CREATE TABLE dati(id INTEGER PRIMARY KEY,nome TEXT);
        INSERT INTO dati VALUES(1,'Alfa'),(2,NULL);
        INSERT INTO gpkg_contents(table_name,data_type,srs_id) VALUES('dati','attributes',NULL);").unwrap();
    drop(conn);
    cli(
        dir.path(),
        &["read", "nativo.gpkg", "--output", "gpkg.arrow"],
        true,
    );
    let batch = read_batch(&dir.path().join("gpkg.arrow"));
    assert_eq!(batch.num_rows(), 2);
    assert_eq!(batch.num_columns(), 2);
    assert_eq!(batch.column_by_name("nome").unwrap().null_count(), 1);
}

#[test]
fn tabelle_vuote_e_attributi_binari_non_diventano_geometrie() {
    let dir = tempfile::tempdir().unwrap();
    for empty in [false, true] {
        let schema = Arc::new(Schema::new(vec![Field::new(
            "geometry",
            DataType::Binary,
            true,
        )]));
        let batch = if empty {
            RecordBatch::new_empty(schema.clone())
        } else {
            RecordBatch::try_new(
                schema.clone(),
                vec![Arc::new(arrow_array::BinaryArray::from(vec![
                    Some(b"attributo".as_slice()),
                    None,
                ]))],
            )
            .unwrap()
        };
        let input = format!("input-{empty}.arrow");
        let mut writer = arrow_ipc::writer::FileWriter::try_new(
            File::create(dir.path().join(&input)).unwrap(),
            &schema,
        )
        .unwrap();
        writer.write(&batch).unwrap();
        writer.finish().unwrap();
        drop(writer);
        for (id, extension) in [("geoparquet", "parquet"), ("gpkg", "gpkg")] {
            let output = format!("tabella-{empty}.{extension}");
            cli(dir.path(), &["write", &input, &output, "--to", id], true);
            let read = cli(dir.path(), &["read", &output], true);
            assert_eq!(read["result"]["rows_read"], batch.num_rows());
            assert!(read["result"]["layer"]["fields"]
                .as_array()
                .unwrap()
                .iter()
                .all(|f| f["geometry"] == false));
            if !empty {
                let delivered = format!("{id}-binary.arrow");
                cli(dir.path(), &["read", &output, "--output", &delivered], true);
                assert_eq!(
                    read_batch(&dir.path().join(delivered))
                        .column_by_name("geometry")
                        .unwrap(),
                    batch.column(0)
                );
            }
        }
    }
}

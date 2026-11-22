//! L-IO2: firme, tabella pubblica e riconoscimento locale attraverso il binario.
use plenora_io_core::registry::{riconosci, FIRME};
use plenora_io_tools::DriverRegistry;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn esegui(args: &[&str]) -> (bool, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_plenora-io"))
        .args(args)
        .args(["--format", "json"])
        .output()
        .expect("binario");
    let bytes = &output.stdout;
    (
        output.status.success(),
        serde_json::from_slice(bytes).expect("busta JSON"),
    )
}

#[test]
fn ogni_driver_ha_una_firma_o_e_solo_dal_nome() {
    let registro = DriverRegistry::predefinito();
    for descriptor in registro.descriptors() {
        let righe: Vec<_> = FIRME
            .iter()
            .filter(|r| r.descrittore.id() == descriptor.id())
            .collect();
        assert!(
            !righe.is_empty(),
            "{} senza firma o dichiarazione solo dal nome",
            descriptor.id()
        );
        for riga in righe {
            assert_eq!(
                serde_json::to_value(riga.descrittore).unwrap(),
                serde_json::to_value(descriptor).unwrap()
            );
            if riga.solo_dal_nome() {
                assert!(matches!(descriptor.id(), "csv" | "filegdb"));
            }
        }
    }
    for riga in FIRME {
        assert!(registro.by_id(riga.descrittore.id()).is_some());
    }
}

#[test]
fn selezione_pubblica_conserva_tutti_i_suffissi() {
    for descriptor in DriverRegistry::predefinito().descriptors() {
        for suffix in descriptor.recognised_suffixes() {
            let path = format!("dato.{}", suffix.to_ascii_uppercase());
            assert_eq!(
                DriverRegistry::driver_for_path(Path::new(&path))
                    .unwrap()
                    .descriptor()
                    .id(),
                descriptor.id()
            );
        }
    }
    for name in ["x.xls", "x.zip", "x.ignoto", ".csv", "nessuno"] {
        assert!(
            DriverRegistry::driver_for_path(Path::new(name)).is_none(),
            "{name}"
        );
    }
}

#[test]
fn riconosce_i_file_convertiti_anche_con_nome_sbagliato() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("punti.csv");
    std::fs::write(&csv, "nome,lon,lat\nalfa,9.19,45.46\n").unwrap();
    for (formato, suffix) in [
        ("gpkg", "gpkg"),
        ("geoparquet", "parquet"),
        ("ipc", "arrow"),
        ("shp", "shp"),
        ("geojson", "geojson"),
        ("kml", "kml"),
        ("xls", "xlsx"),
        ("dxf", "dxf"),
    ] {
        let path = dir.path().join(format!("punti.{suffix}"));
        let mut args = vec![
            "convert",
            csv.to_str().unwrap(),
            path.to_str().unwrap(),
            "--from",
            "csv",
            "--to",
            formato,
            "--assume-crs",
            "OGC:CRS84",
            "--in-opt",
            "x_column=lon",
            "--in-opt",
            "y_column=lat",
        ];
        if formato == "shp" {
            args.extend(["--out-opt", "publish_mode=loose_shapefile_set"]);
        }
        let (ok, result) = esegui(&args);
        assert!(ok, "convert {formato}: {result}");
        let (ok, result) = esegui(&["recognize", path.to_str().unwrap()]);
        assert!(ok, "recognize {formato}: {result}");
        assert_eq!(result["command"], "recognize");
        assert_eq!(result["contract"], "plenora-io-recognize-v1");
        assert_eq!(result["result"]["content"]["id"], formato, "{result}");
        assert_eq!(result["result"]["name"]["id"], formato, "{result}");
        let rinominato = dir.path().join(format!("{formato}.csv"));
        std::fs::copy(&path, &rinominato).unwrap();
        let (ok, result) = esegui(&["recognize", rinominato.to_str().unwrap()]);
        assert!(ok, "{result}");
        assert_eq!(result["result"]["content"]["id"], formato, "{result}");
        assert_eq!(result["result"]["name"]["id"], "csv", "{result}");
    }
}

#[test]
fn sconosciuti_csv_e_errori_locali() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.csv");
    std::fs::write(&path, "a,b\n1,2").unwrap();
    let (_, result) = esegui(&["recognize", path.to_str().unwrap()]);
    assert_eq!(result["result"]["content"]["id"], "csv");
    let unknown = dir.path().join("x.bin");
    std::fs::write(&unknown, b"ignoto").unwrap();
    let (ok, result) = esegui(&["recognize", unknown.to_str().unwrap()]);
    assert!(ok);
    assert!(result["result"]["content"].is_null());
    assert!(result["result"]["name"].is_null());
    assert!(riconosci(b"ignoto", None).is_none());
    for args in [
        vec!["recognize"],
        vec!["recognize", "assente"],
        vec!["recognize", "a", "b"],
        vec!["recognize", path.to_str().unwrap(), "--from", "csv"],
        vec!["recognize", path.to_str().unwrap(), "--source-stdin"],
    ] {
        let (ok, result) = esegui(&args);
        assert!(!ok, "{result}");
        assert_eq!(result["status"], "error");
        assert_eq!(result["command"], "recognize");
    }
}

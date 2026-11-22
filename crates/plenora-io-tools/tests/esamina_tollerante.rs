//! L-IO3: `io.inspect` tollerante con proposte, attraverso il binario.
//!
//! # Il difetto che queste prove fissano
//!
//! Fino alla 10.0.0 uno Shapefile senza `.prj`, un CSV o un XLSX con colonne
//! geometriche e senza `--assume-crs` fermavano `io.inspect` con lo stesso
//! errore `crs` che fermava `io.read` -- e con lo stesso codice di filo
//! `CRS_REQUIRED` di un `.prj` malformato, dove fornire un CRS non e' la
//! risposta. Chi doveva chiedere all'utente «quale CRS?» non aveva lo schema,
//! e non sapeva distinguere l'assenza dall'errore.
//!
//! Ora il layer si descrive, `status.readable` e' falso con `error.code`
//! `CRS_REQUIRED`, e `proposals` porta i candidati; `io.read` sullo stesso
//! file risponde `CRS_REQUIRED`, non «scegliere --layer». Un `.prj` malformato
//! e' `CRS_INVALID`.
//!
//! # Perche' passa dal binario
//!
//! `proposals` e `row_estimate` sono chiavi del contratto `plenora-io-inspect-v1`,
//! e la prova che le emette e' la prova sulla busta, non su una struttura Rust.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

const BINARIO: &str = env!("CARGO_BIN_EXE_plenora-io");

fn esegui(argomenti: &[&str]) -> Value {
    let uscita = Command::new(BINARIO)
        .args(argomenti)
        .args(["--format", "json"])
        .output()
        .expect("il binario parte");
    match serde_json::from_slice(&uscita.stdout) {
        Ok(documento) => documento,
        Err(errore) => panic!(
            "stdout non e' JSON ({errore}): {}",
            String::from_utf8_lossy(&uscita.stderr)
        ),
    }
}

/// Un CSV con due colonne di coordinate dal nome convenzionale.
fn csv_con_coordinate(dir: &Path) -> String {
    let sorgente = dir.join("punti.csv");
    std::fs::write(&sorgente, "nome,lon,lat\nalfa,9.19,45.46\n").expect("CSV scritto");
    sorgente.to_str().expect("UTF-8").to_owned()
}

/// Lo stesso CSV convertito nel formato chiesto, con il CRS dichiarato.
fn converti(dir: &Path, sorgente: &str, formato: &str, destinazione: &str) -> String {
    let uscita = dir.join(destinazione).to_str().expect("UTF-8").to_owned();
    let mut argomenti = vec![
        "convert",
        sorgente,
        &uscita,
        "--from",
        "csv",
        "--to",
        formato,
        "--assume-crs",
        "EPSG:4326",
        "--in-opt",
        "x_column=lon",
        "--in-opt",
        "y_column=lat",
    ];
    if formato == "shp" {
        argomenti.extend(["--out-opt", "publish_mode=loose_shapefile_set"]);
    }
    let documento = esegui(&argomenti);
    assert!(
        documento.get("result").is_some(),
        "conversione verso {formato}: {documento}"
    );
    uscita
}

fn layer_unico(documento: &Value) -> &Value {
    assert_eq!(documento["status"], "ok", "{documento}");
    let layers = documento["result"]["layers"]
        .as_array()
        .expect("layers e' un elenco");
    assert_eq!(layers.len(), 1, "{documento}");
    &layers[0]
}

fn codice_del_rifiuto(layer: &Value) -> &str {
    assert_eq!(layer["status"]["readable"], false, "{layer}");
    layer["status"]["error"]["error"]["code"]
        .as_str()
        .expect("il rifiuto porta un codice")
}

#[test]
fn un_csv_senza_geometria_dichiarata_propone_le_colonne_dal_nome_e_dal_tipo() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    let documento = esegui(&["inspect", &csv]);
    let layer = layer_unico(&documento);
    assert_eq!(layer["status"]["readable"], true, "{layer}");
    assert!(layer["geometry"].is_null(), "{layer}");
    assert_eq!(
        layer["proposals"]["geometry"],
        serde_json::json!([{
            "options": {"x_column": "lon", "y_column": "lat"},
            "reason": "name_and_type"
        }]),
        "{layer}"
    );
    assert_eq!(layer["proposals"]["crs"], serde_json::json!([]));
    assert_eq!(layer["proposals"]["dbf_encoding"], serde_json::json!([]));
    assert!(
        layer["row_estimate"].is_null(),
        "il CSV non dichiara le righe: {layer}"
    );
}

#[test]
fn una_geometria_dichiarata_senza_crs_descrive_il_layer_e_rifiuta_la_lettura() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    let opzioni = ["--opt", "x_column=lon", "--opt", "y_column=lat"];

    let mut argomenti = vec!["inspect", &csv];
    argomenti.extend(opzioni);
    let documento = esegui(&argomenti);
    let layer = layer_unico(&documento);
    assert_eq!(codice_del_rifiuto(layer), "CRS_REQUIRED");
    assert_eq!(layer["status"]["error"]["error"]["category"], "crs");
    assert_eq!(
        layer["geometry"]["crs_resolution"]["status"], "missing",
        "{layer}"
    );
    // Lo schema c'e' tutto, tipi compresi: e' cio' che serve per chiedere.
    let campi = layer["fields"].as_array().expect("fields");
    assert_eq!(campi.len(), 2, "{layer}");
    assert_eq!(campi[0]["geometry"], true);
    assert_eq!(campi[1]["name"], "nome");
    assert_eq!(layer["proposals"]["geometry"], serde_json::json!([]));

    // La lettura risponde con lo stesso codice, non con «scegliere --layer».
    let mut argomenti = vec!["read", &csv];
    argomenti.extend(opzioni);
    let lettura = esegui(&argomenti);
    assert_eq!(lettura["status"], "error", "{lettura}");
    assert_eq!(lettura["error"]["code"], "CRS_REQUIRED", "{lettura}");

    // Con l'opzione il layer si legge.
    argomenti.extend(["--assume-crs", "EPSG:4326"]);
    let lettura = esegui(&argomenti);
    assert_eq!(lettura["status"], "ok", "{lettura}");
}

#[test]
fn uno_shapefile_senza_prj_propone_epsg_4326_dal_riquadro_e_dichiara_le_righe() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    let shp = converti(dir.path(), &csv, "shp", "punti.shp");
    std::fs::remove_file(Path::new(&shp).with_extension("prj")).expect(".prj tolto");

    let documento = esegui(&["inspect", &shp]);
    let layer = layer_unico(&documento);
    assert_eq!(codice_del_rifiuto(layer), "CRS_REQUIRED");
    assert_eq!(
        layer["proposals"]["crs"],
        serde_json::json!([{"id": "EPSG:4326", "reason": "geographic_extent"}]),
        "{layer}"
    );
    assert_eq!(
        layer["row_estimate"],
        serde_json::json!({"rows": 1, "source": "exact"}),
        "{layer}"
    );
    assert!(
        layer["fields"]
            .as_array()
            .is_some_and(|campi| campi.len() == 2),
        "{layer}"
    );

    let lettura = esegui(&["read", &shp]);
    assert_eq!(lettura["error"]["code"], "CRS_REQUIRED", "{lettura}");
    let lettura = esegui(&["read", &shp, "--assume-crs", "EPSG:4326"]);
    assert_eq!(lettura["status"], "ok", "{lettura}");
    let ispezione = esegui(&["inspect", &shp, "--assume-crs", "EPSG:4326"]);
    let layer = layer_unico(&ispezione);
    assert_eq!(layer["status"]["readable"], true);
    assert_eq!(layer["proposals"]["crs"], serde_json::json!([]));
}

#[test]
fn un_prj_malformato_non_e_un_crs_mancante() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    let shp = converti(dir.path(), &csv, "shp", "rotto.shp");
    std::fs::write(
        Path::new(&shp).with_extension("prj"),
        "PROJCS[\"senza fine\"",
    )
    .expect(".prj riscritto");
    let documento = esegui(&["inspect", &shp]);
    assert_eq!(documento["status"], "error", "{documento}");
    assert_eq!(documento["error"]["code"], "CRS_INVALID", "{documento}");
    assert_eq!(documento["error"]["category"], "crs");
}

#[test]
fn un_xlsx_propone_la_colonna_wkt_e_senza_crs_rifiuta_il_foglio() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    let xlsx = converti(dir.path(), &csv, "xls", "punti.xlsx");

    // La conversione scrive la geometria come colonna WKT `geometry`: senza
    // opzioni e' un attributo di testo dal nome convenzionale.
    let documento = esegui(&["inspect", &xlsx]);
    let layer = layer_unico(&documento);
    assert_eq!(layer["status"]["readable"], true, "{layer}");
    assert_eq!(
        layer["proposals"]["geometry"],
        serde_json::json!([{"options": {"wkt_column": "geometry"}, "reason": "name_and_type"}]),
        "{layer}"
    );

    let documento = esegui(&["inspect", &xlsx, "--opt", "wkt_column=geometry"]);
    let layer = layer_unico(&documento);
    assert_eq!(codice_del_rifiuto(layer), "CRS_REQUIRED");
    assert_eq!(layer["geometry"]["crs_resolution"]["status"], "missing");
    assert_eq!(layer["proposals"]["geometry"], serde_json::json!([]));

    let lettura = esegui(&["read", &xlsx, "--opt", "wkt_column=geometry"]);
    assert_eq!(lettura["error"]["code"], "CRS_REQUIRED", "{lettura}");
}

#[test]
fn gpkg_e_geoparquet_dichiarano_righe_e_fonte_del_formato() {
    let dir = tempfile::tempdir().expect("tempdir");
    let csv = csv_con_coordinate(dir.path());
    for (formato, nome, fonte) in [
        ("gpkg", "punti.gpkg", "index"),
        ("geoparquet", "punti.parquet", "metadata"),
    ] {
        let path = converti(dir.path(), &csv, formato, nome);
        let documento = esegui(&["inspect", &path]);
        let layer = layer_unico(&documento);
        assert_eq!(
            layer["row_estimate"],
            serde_json::json!({"rows": 1, "source": fonte}),
            "{documento}"
        );
    }
}

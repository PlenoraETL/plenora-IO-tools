//! Fixture sintetiche originali, costruite qui offline: header dBASE III di
//! 32 byte, un descrittore di 32, terminatore 0x0d, flag attivo e payload
//! esatto fornito dal test. Nessun writer numerico genera i byte sotto prova.
use super::*;

#[test]
fn native_dbf_date_declares_utf8_coercion_by_field_index() {
    let (_dir, path) = fixture(b'D', 0, b"20240229", 0, None);
    let dataset = ShpDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    let mut reader = dataset.open_layer_reader(&req()).unwrap();
    let batch = reader.next_batch().unwrap().unwrap();
    assert_eq!(
        batch.schema().field(1).data_type(),
        &arrow_schema::DataType::Utf8
    );
    let values = batch
        .column(1)
        .as_any()
        .downcast_ref::<arrow_array::StringArray>()
        .unwrap();
    assert_eq!(values.value(0), "2024-02-29");
    let report = reader.loss_report();
    assert_eq!(report.counts["coercion tipo attributo"], 1);
    let example = report
        .esempi_canonici()
        .find(|e| e.category == "coercion tipo attributo")
        .unwrap();
    assert_eq!(example.posizione.field_index, Some(1));
    assert!(!example.context.contains("valore"));
}

fn fixture(
    kind: u8,
    scale: u8,
    payload: &[u8],
    ldid: u8,
    cpg: Option<&[u8]>,
) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("raw.shp");
    let mut writer = shapefile::ShapeWriter::from_path(&path).unwrap();
    writer.write_shape(&Point::new(0.0, 0.0)).unwrap();
    drop(writer);
    let mut dbf = vec![0_u8; 65];
    dbf[0] = 3;
    dbf[1..4].copy_from_slice(&[126, 11, 2]);
    dbf[4..8].copy_from_slice(&1_u32.to_le_bytes());
    dbf[8..10].copy_from_slice(&65_u16.to_le_bytes());
    dbf[10..12].copy_from_slice(&u16::try_from(payload.len() + 1).unwrap().to_le_bytes());
    dbf[29] = ldid;
    dbf[32..38].copy_from_slice(b"valore");
    dbf[43] = kind;
    dbf[48] = u8::try_from(payload.len()).unwrap();
    dbf[49] = scale;
    dbf[64] = 0x0d;
    dbf.push(b' ');
    dbf.extend_from_slice(payload);
    dbf.push(0x1a);
    std::fs::write(path.with_extension("dbf"), dbf).unwrap();
    std::fs::write(path.with_extension("prj"), EPSG_3003_WKT).unwrap();
    if let Some(cpg) = cpg {
        std::fs::write(path.with_extension("cpg"), cpg).unwrap();
    }
    (dir, path)
}

fn read(path: &Path) -> Result<RecordBatch> {
    let dataset = ShpDriver.open(Source::Path(path.to_owned()), opzioni_lettura())?;
    let mut reader = dataset.open_layer_reader(&req())?;
    let batch = reader.next_batch()?.unwrap();
    assert!(!reader
        .loss_report()
        .counts
        .contains_key("native_field_order_changed"));
    assert!(reader.next_batch()?.is_none());
    Ok(batch)
}

#[test]
fn float_e_numeric_conservano_il_decimale_senza_passare_da_f32() {
    for kind in *b"FN" {
        for (text, expected) in [
            ("16777217.00000000", 16_777_217.0_f64),
            ("1.23456789", 1.234_567_89),
            ("0.10000000", 0.1),
            ("9007199254740992.00", 9_007_199_254_740_992.0),
            ("-0.00000000", -0.0),
        ] {
            let (_dir, path) = fixture(kind, 8, format!("{text:>20}").as_bytes(), 0, None);
            let batch = read(&path).unwrap();
            let values = batch
                .column(1)
                .as_any()
                .downcast_ref::<arrow_array::Float64Array>()
                .unwrap();
            assert_eq!(values.value(0).to_bits(), expected.to_bits());
        }
        for text in [
            "-9999999999.99999999",
            "9007199254740993.00",
            "0.123456789012345678",
            "1e-999",
        ] {
            let (_dir, path) = fixture(kind, 8, format!("{text:>20}").as_bytes(), 0, None);
            let error = read(&path).unwrap_err();
            assert!(!error.to_string().contains(text));
        }
    }
}

#[test]
fn character_preserva_spazi_iniziali_e_rifiuta_nul() {
    let (_dir, path) = fixture(b'C', 0, b"  a  ", 0, None);
    let batch = read(&path).unwrap();
    let values = batch
        .column(1)
        .as_any()
        .downcast_ref::<arrow_array::StringArray>()
        .unwrap();
    assert_eq!(values.value(0), "  a");
    let (_dir, path) = fixture(b'C', 0, b"p\0q", 0, None);
    assert!(read(&path).is_err());
}

#[test]
fn codepage_esplicita_concordanza_cpg_e_nessuna_sostituzione() {
    for (ldid, cpg, payload, expected) in [
        (0x57, None, &b"Citt\xe0"[..], "Città"),
        (0, Some(&b"1252"[..]), &b"Citt\xe0"[..], "Città"),
        (0x57, Some(&b"UTF-8"[..]), "Città".as_bytes(), "Città"),
        (
            0x57,
            Some(&b"1252"[..]),
            &b"\x80\x96"[..],
            "\u{20ac}\u{2013}",
        ),
        (0x03, Some(&b"CP1252"[..]), &b"\x80"[..], "\u{20ac}"),
        (
            0xf0,
            Some(&b"65001"[..]),
            &b"Citt\xc3\xa0"[..],
            "Citt\u{e0}",
        ),
        (0, Some(&b"CP1252"[..]), &b"\x80"[..], "€"),
        (0, Some(&b"ISO-8859-1"[..]), &b"\x80"[..], "\u{80}"),
    ] {
        let (_dir, path) = fixture(b'C', 0, payload, ldid, cpg);
        let batch = read(&path).unwrap();
        let values = batch
            .column(1)
            .as_any()
            .downcast_ref::<arrow_array::StringArray>()
            .unwrap();
        assert_eq!(values.value(0), expected);
    }
    for (ldid, cpg, payload) in [
        (0, None, &b"Citt\xe0"[..]),
        (0xf0, None, &b"Citt\xe0"[..]),
        (0x57, Some(&b"UTF-8"[..]), &b"Citt\xe0"[..]),
        (0xfe, None, &b"ascii"[..]),
        (0xf0, Some(&b"unknown"[..]), &b"ascii"[..]),
    ] {
        let (_dir, path) = fixture(b'C', 0, payload, ldid, cpg);
        assert!(read(&path).is_err());
    }
}

#[test]
fn codepage_valida_anche_i_nomi_e_il_sidecar() {
    let (_dir, path) = fixture(b'C', 0, b"ascii", 0x57, None);
    let mut dbf = std::fs::read(path.with_extension("dbf")).unwrap();
    dbf[32..43].fill(0);
    dbf[32..37].copy_from_slice(b"citt\xe0");
    std::fs::write(path.with_extension("dbf"), &dbf).unwrap();
    assert_eq!(read(&path).unwrap().schema().field(1).name(), "città");
    dbf[29] = 0xf0;
    std::fs::write(path.with_extension("dbf"), dbf).unwrap();
    assert!(read(&path).is_err());

    let (_dir, path) = fixture(b'C', 0, b"ascii", 0xf0, Some(&[b'A'; 129]));
    assert!(read(&path).is_err());
    std::fs::write(path.with_extension("cpg"), [0xff]).unwrap();
    assert!(read(&path).is_err());
}

#[test]
fn dichiarazioni_codepage_discordi_sono_rifiutate() {
    for (ldid, cpg, payload) in [
        (0xf0, &b"1252"[..], &b"Citt\xc3\xa0"[..]),
        (0x03, &b"1251"[..], &b"\xe0"[..]),
        (0xc8, &b"1251"[..], &b"ascii"[..]),
        (0xc9, &b"1252"[..], &b"ascii"[..]),
        (0xca, &b"1253"[..], &b"ascii"[..]),
        (0xcb, &b"1254"[..], &b"ascii"[..]),
    ] {
        let (_dir, path) = fixture(b'C', 0, payload, ldid, Some(cpg));
        assert!(read(&path).is_err(), "LDID {ldid:x}");
    }
}

#[test]
fn ansi_ambiguo_e_windows_1252_non_definito_sono_rifiutati() {
    for byte in 0x80..=0x9f {
        let (_dir, path) = fixture(b'C', 0, &[byte], 0x57, None);
        assert!(read(&path).is_err(), "byte {byte:x}");
    }
    for byte in [0x81, 0x8d, 0x8f, 0x90, 0x9d] {
        for (ldid, cpg) in [
            (0x03, None),
            (0, Some(&b"1252"[..])),
            (0x57, Some(&b"1252"[..])),
        ] {
            let (_dir, path) = fixture(b'C', 0, &[byte], ldid, cpg);
            assert!(read(&path).is_err(), "byte {byte:x}");
        }
    }
}

#[test]
fn character_accetta_solo_nul_finali_come_padding() {
    for (payload, expected) in [
        (&b"  a\0\0"[..], Some("  a")),
        (&b"  a  \0\0"[..], Some("  a")),
        (&b"\0\0"[..], None),
        (&b"  \0\0"[..], None),
    ] {
        let (_dir, path) = fixture(b'C', 0, payload, 0, None);
        let batch = read(&path).unwrap();
        let values = batch
            .column(1)
            .as_any()
            .downcast_ref::<arrow_array::StringArray>()
            .unwrap();
        assert_eq!(values.iter().next().unwrap(), expected);
    }
    for payload in [&b"a\0b\0"[..], &b"a\0 \0"[..], &b"\0a"[..]] {
        let (_dir, path) = fixture(b'C', 0, payload, 0, None);
        assert!(read(&path).is_err());
    }
}

#[test]
fn tempo_remoto_dbf_dates() {
    for payload in [
        b"00000101",
        b"00010101",
        b"99991231",
        b"20000229",
        b"20230229",
    ] {
        let (_dir, path) = fixture(b'D', 0, payload, 0, None);
        assert!(read(&path).is_ok());
    }
    for payload in [b"00000000", b"99999999", b"abcdefgh"] {
        let (_dir, path) = fixture(b'D', 0, payload, 0, None);
        assert!(read(&path).is_err(), "{payload:?}");
    }
    let (_dir, path) = fixture(b'D', 0, b"        ", 0, None);
    assert!(read(&path).is_ok());
}

// --- L-IO3: candidate di codifica e scelta ------------------------------------

use plenora_io_model::proposte::RagioneCodifica;

fn candidate(dataset: &dyn OpenDatasetHandle) -> Vec<(String, RagioneCodifica)> {
    dataset
        .proposte(LayerId(0))
        .dbf_encoding
        .iter()
        .map(|c| (c.encoding.clone(), c.reason))
        .collect()
}

/// Un LDID sconosciuto non ferma piu' l'apertura: il layer e' enumerato con
/// schema vuoto e rifiutato, e le candidate sono quelle che decodificano
/// davvero i byte. `Citt\xe0` non e' UTF-8 ne' ASCII; e' Windows-125x e Latin-1.
#[test]
fn una_codepage_ignota_rifiuta_il_layer_e_propone_le_candidate() {
    let (_dir, path) = fixture(b'C', 0, b"Citt\xe0", 0xfe, None);
    let dataset = ShpDriver
        .open(Source::Path(path.clone()), opzioni_lettura())
        .expect("l'apertura e' tollerante");
    let rifiuto = dataset.rifiuto_del_layer(LayerId(0)).expect("rifiutato");
    assert!(
        crate::dbf_fidelity::e_errore_di_codifica(&rifiuto),
        "{rifiuto:?}"
    );
    assert!(dataset.layers()[0].contract.schema.fields().is_empty());
    assert!(dataset.righe_stimate(LayerId(0)).is_none());
    let proposte = dataset.proposte(LayerId(0));
    let nomi: Vec<&str> = proposte
        .dbf_encoding
        .iter()
        .map(|c| c.encoding.as_str())
        .collect();
    assert!(!nomi.contains(&"utf-8"), "{nomi:?}");
    assert!(!nomi.contains(&"ascii"), "{nomi:?}");
    assert!(nomi.contains(&"windows-1252"), "{nomi:?}");
    assert!(nomi.contains(&"iso-8859-1"), "{nomi:?}");
    for (_, ragione) in candidate(dataset.as_ref()) {
        assert_eq!(
            ragione,
            RagioneCodifica::ExactDecode,
            "nessuna e' dichiarata"
        );
    }
    assert!(read(&path).is_err(), "la lettura resta rifiutata");

    // La scelta vince sull'LDID ignoto, e il testo e' quello.
    let dataset = ShpDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_format_option("encoding", "windows-1252"),
        )
        .unwrap();
    assert!(dataset.rifiuto_del_layer(LayerId(0)).is_none());
    assert!(dataset.proposte(LayerId(0)).vuote());
    let batch = dataset
        .open_layer_reader(&req())
        .unwrap()
        .next_batch()
        .unwrap()
        .unwrap();
    let values = batch
        .column(1)
        .as_any()
        .downcast_ref::<arrow_array::StringArray>()
        .unwrap();
    assert_eq!(values.value(0), "Città");
}

/// Testo tutto ASCII con codepage ignota: ogni scelta darebbe lo stesso testo,
/// e si propone solo `ascii`.
#[test]
fn un_testo_tutto_ascii_con_codepage_ignota_propone_solo_ascii() {
    let (_dir, path) = fixture(b'C', 0, b"ascii", 0xfe, None);
    let dataset = ShpDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    assert_eq!(
        candidate(dataset.as_ref()),
        vec![("ascii".to_owned(), RagioneCodifica::ExactDecode)]
    );
}

/// L'ANSI ambiguo (LDID `0x57`) con un byte in `0x80..=0x9f` e' rifiutato, e
/// fra le candidate Windows-1252 e' segnata come dichiarata dal file.
#[test]
fn la_codifica_dichiarata_che_decodifica_e_segnata_come_dichiarata() {
    let (_dir, path) = fixture(b'C', 0, b"\x80", 0x57, None);
    let dataset = ShpDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    let candidate = candidate(dataset.as_ref());
    assert!(
        candidate.contains(&("windows-1252".to_owned(), RagioneCodifica::Declared)),
        "{candidate:?}"
    );
    assert!(
        candidate.contains(&("iso-8859-1".to_owned(), RagioneCodifica::ExactDecode)),
        "{candidate:?}"
    );
    assert!(candidate
        .iter()
        .all(|(nome, _)| nome != "utf-8" && nome != "ascii"));
}

/// Un `.cpg` che dichiara UTF-8 su byte Windows-1252 rifiuta il layer; la
/// scelta esplicita vince sul `.cpg`, e i nomi dei campi seguono la scelta.
#[test]
fn la_scelta_vince_sul_cpg_anche_per_i_nomi() {
    let (_dir, path) = fixture(b'C', 0, b"Citt\xe0", 0x57, Some(b"UTF-8"));
    let mut dbf = std::fs::read(path.with_extension("dbf")).unwrap();
    dbf[32..43].fill(0);
    dbf[32..37].copy_from_slice(b"citt\xe0");
    std::fs::write(path.with_extension("dbf"), &dbf).unwrap();
    let dataset = ShpDriver
        .open(Source::Path(path.clone()), opzioni_lettura())
        .unwrap();
    assert!(dataset.rifiuto_del_layer(LayerId(0)).is_some());
    let dataset = ShpDriver
        .open(
            Source::Path(path),
            opzioni_lettura().with_format_option("encoding", "windows-1252"),
        )
        .unwrap();
    assert!(dataset.rifiuto_del_layer(LayerId(0)).is_none());
    assert_eq!(dataset.layers()[0].contract.schema.field(1).name(), "città");
    let batch = dataset
        .open_layer_reader(&req())
        .unwrap()
        .next_batch()
        .unwrap()
        .unwrap();
    let values = batch
        .column(1)
        .as_any()
        .downcast_ref::<arrow_array::StringArray>()
        .unwrap();
    assert_eq!(values.value(0), "Città");
}

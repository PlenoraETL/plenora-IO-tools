use super::*;

#[test]
fn explicit_aliases_decode_cp1252_and_system_never_guesses() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("encoding.dbf");
    std::fs::write(&path, [0_u8; 32]).unwrap();
    for alias in ["ANSI 1252", " ansi  1252 ", "Cp 1252", " windows-1252 "] {
        std::fs::write(path.with_extension("cpg"), alias).unwrap();
        let encoding = TextEncoding::from_path(&path, None).unwrap();
        assert_eq!(encoding.decode(&[0x80, 0xe9]).unwrap(), "€é");
    }
    for alias in ["System", " system ", "ANSI", "ANSI 9999"] {
        std::fs::write(path.with_extension("cpg"), alias).unwrap();
        let error = TextEncoding::from_path(&path, None).unwrap_err();
        assert!(super::e_errore_di_codifica(&error), "{error:?}");
    }
}

#[test]
fn encoding_identity_is_independent_of_message_text() {
    let mut error = super::codepage_error();
    error.message = "messaggio alternativo".to_owned();
    assert!(super::e_errore_di_codifica(&error));
    let impostor = plenora_io_model::PlenoraIoError::formato_redatto(
        "shp",
        &plenora_io_model::PublicMessage::Curated(
            plenora_io_model::error_table::Situation::DbfEncodingUndecidable
                .rule()
                .message,
        ),
    );
    assert!(!super::e_errore_di_codifica(&impostor));
}

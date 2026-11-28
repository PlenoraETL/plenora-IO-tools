use super::*;

fn id(bytes: &[u8], nome: Option<&str>) -> Option<&'static str> {
    riconosci(bytes, nome).map(FormatDescriptor::id)
}

#[test]
fn enumerazione_di_ogni_firma() {
    for riga in FIRME {
        match riga.firma {
            Firma::Prefisso(bytes) => {
                assert_eq!(id(bytes, Some("errato.csv")), Some(riga.descrittore.id()));
                for n in 0..bytes.len() {
                    assert_eq!(id(&bytes[..n], None), None);
                }
            }
            Firma::Testo {
                apertura, contiene, ..
            } => {
                let bytes = [apertura, b"\n", contiene].concat();
                assert_eq!(id(&bytes, Some("errato.csv")), Some(riga.descrittore.id()));
            }
            Firma::Zip(_) => {
                for voce in [b"[Content_Types].xml".as_slice(), b"xl/workbook.xml"] {
                    let mut bytes = vec![0; 30];
                    bytes[..4].copy_from_slice(b"PK\x03\x04");
                    bytes[26..28]
                        .copy_from_slice(&u16::try_from(voce.len()).unwrap().to_le_bytes());
                    bytes.extend(voce);
                    assert_eq!(id(&bytes, Some("errato.kmz")), Some("xls"));
                }
            }
            Firma::SoloNome { .. } => {
                assert!(matches!(riga.descrittore.id(), "csv" | "filegdb"));
            }
        }
    }
}

#[test]
fn zip_rispetta_i_confini_del_primo_nome() {
    let mut bytes = vec![0; 30];
    bytes[..4].copy_from_slice(b"PK\x03\x04");
    bytes[26..28].copy_from_slice(&4_u16.to_le_bytes());
    bytes.extend(b"data[Content_Types].xml");
    assert_eq!(id(&bytes, None), None);
    assert_eq!(id(&bytes, Some("x.zip")), Some("shp"));
    bytes[26..28].copy_from_slice(&u16::MAX.to_le_bytes());
    assert_eq!(id(&bytes, None), None);
    for n in 0..bytes.len() {
        assert_eq!(id(&bytes[..n], None), None);
    }
}

#[test]
fn ambiguita_zip_e_ripiego_csv() {
    for (nome, atteso) in [
        ("x.kmz", Some("kml")),
        ("x.XLSX", Some("xls")),
        ("x.zip", Some("shp")),
        ("x.csv", None),
    ] {
        assert_eq!(id(b"PK\x03\x04", Some(nome)), atteso);
    }
    assert_eq!(id(b"PK\x03\x04", None), None);
    assert_eq!(id(b"a,b\n1,2", Some("x.CSV")), Some("csv"));
    assert_eq!(id(b"sconosciuto", Some("x.gpkg")), None);
    assert_eq!(
        id(b"\xef\xbb\xbf \n<?xml version=\"1.0\"?><kml>", None),
        Some("kml")
    );
    assert_eq!(id(b"non XML <kml", None), None);
    assert_eq!(id(b"non JSON \"Feature\"", None), None);
    assert_eq!(id(b"", None), None);
}

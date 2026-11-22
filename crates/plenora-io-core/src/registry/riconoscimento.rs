//! Firme leggere: riconoscere un contenitore non ne valida il contenuto.
use super::descrittori;
use crate::FormatDescriptor;

#[derive(Clone, Copy)]
enum Firma {
    Prefisso(&'static [u8]),
    Testo {
        apertura: &'static [u8],
        contiene: &'static [u8],
        ignora_spazi: bool,
    },
    Zip(FirmaZip),
    SoloNome {
        ripiego: Option<&'static str>,
    },
}

#[derive(Clone, Copy)]
struct FirmaZip {
    magic: &'static [u8],
    primo_nome: &'static [u8],
    prefisso_nome: &'static [u8],
    alternative: &'static [(&'static str, &'static FormatDescriptor)],
}

/// Una riga della tabella dichiarativa; i formati senza firma sono espliciti.
pub struct FirmeFormato {
    pub descrittore: &'static FormatDescriptor,
    firma: Firma,
}

impl FirmeFormato {
    #[must_use]
    pub const fn solo_dal_nome(&self) -> bool {
        matches!(self.firma, Firma::SoloNome { .. })
    }
}

/// Unica tabella delle firme, ordinata per precedenza. ZIP e' un contenitore
/// ambiguo: il primo nome identifica XLSX, il suffisso sceglie le alternative.
pub static FIRME: &[FirmeFormato] = &[
    FirmeFormato {
        descrittore: &descrittori::gpkg::DESCRIPTOR,
        firma: Firma::Prefisso(b"SQLite format 3\0"),
    },
    FirmeFormato {
        descrittore: &descrittori::geoparquet::DESCRIPTOR,
        firma: Firma::Prefisso(b"PAR1"),
    },
    FirmeFormato {
        descrittore: &descrittori::ipc::DESCRIPTOR,
        firma: Firma::Prefisso(b"ARROW1"),
    },
    FirmeFormato {
        descrittore: &descrittori::shp::DESCRIPTOR,
        firma: Firma::Prefisso(&[0, 0, 0x27, 0x0a]),
    },
    FirmeFormato {
        descrittore: &descrittori::kml::DESCRIPTOR,
        firma: Firma::Testo {
            apertura: b"<",
            contiene: b"<kml",
            ignora_spazi: true,
        },
    },
    FirmeFormato {
        descrittore: &descrittori::geojson::DESCRIPTOR,
        firma: Firma::Testo {
            apertura: b"{",
            contiene: b"\"FeatureCollection\"",
            ignora_spazi: true,
        },
    },
    FirmeFormato {
        descrittore: &descrittori::geojson::DESCRIPTOR,
        firma: Firma::Testo {
            apertura: b"{",
            contiene: b"\"Feature\"",
            ignora_spazi: true,
        },
    },
    FirmeFormato {
        descrittore: &descrittori::dxf::DESCRIPTOR,
        firma: Firma::Testo {
            apertura: b"  0",
            contiene: b"SECTION",
            ignora_spazi: false,
        },
    },
    FirmeFormato {
        descrittore: &descrittori::xls::DESCRIPTOR,
        firma: Firma::Zip(FirmaZip {
            magic: b"PK\x03\x04",
            primo_nome: b"[Content_Types].xml",
            prefisso_nome: b"xl/",
            alternative: &[
                ("kmz", &descrittori::kml::DESCRIPTOR),
                ("xlsx", &descrittori::xls::DESCRIPTOR),
                ("zip", &descrittori::shp::DESCRIPTOR),
                ("shp", &descrittori::shp::DESCRIPTOR),
            ],
        }),
    },
    FirmeFormato {
        descrittore: &descrittori::csv::DESCRIPTOR,
        firma: Firma::SoloNome {
            ripiego: Some("csv"),
        },
    },
    FirmeFormato {
        descrittore: &descrittori::filegdb::DESCRIPTOR,
        firma: Firma::SoloNome { ripiego: None },
    },
];

fn testo(inizio: &[u8]) -> &[u8] {
    let inizio = inizio.strip_prefix(b"\xef\xbb\xbf").unwrap_or(inizio);
    inizio.trim_ascii_start()
}

fn estensione(nome: Option<&str>) -> Option<&str> {
    std::path::Path::new(nome?).extension()?.to_str()
}

fn zip(
    inizio: &[u8],
    nome: Option<&str>,
    firma: FirmaZip,
    descrittore: &'static FormatDescriptor,
) -> Option<&'static FormatDescriptor> {
    // Nome del primo local file header, non una ricerca nei dati compressi.
    let prima_voce = inizio.get(26..28).and_then(|len| {
        let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
        inizio.get(30..30 + len)
    });
    if prima_voce
        .is_some_and(|voce| voce == firma.primo_nome || voce.starts_with(firma.prefisso_nome))
    {
        return Some(descrittore);
    }
    let ext = estensione(nome)?;
    firma
        .alternative
        .iter()
        .find_map(|(suffisso, descrittore)| {
            ext.eq_ignore_ascii_case(suffisso).then_some(*descrittore)
        })
}

/// Riconosce il formato dai primi byte, senza aprire o validare il dataset.
///
/// Il nome disambigua ZIP; CSV e' il solo ripiego senza firma. Un prefisso
/// insufficiente o sconosciuto rende `None`. SQLite e PAR1 identificano il
/// contenitore, non certificano le estensioni geospaziali. IPC stream e
/// directory `FileGDB` non hanno una firma qui riconosciuta.
#[must_use]
pub fn riconosci(inizio: &[u8], nome: Option<&str>) -> Option<&'static FormatDescriptor> {
    for riga in FIRME {
        let corrisponde = match riga.firma {
            Firma::Prefisso(firma) => inizio.starts_with(firma),
            Firma::Testo {
                apertura,
                contiene,
                ignora_spazi,
            } => {
                let bytes = if ignora_spazi { testo(inizio) } else { inizio };
                bytes.starts_with(apertura) && bytes.windows(contiene.len()).any(|w| w == contiene)
            }
            Firma::Zip(firma) => {
                if inizio.starts_with(firma.magic) {
                    return zip(inizio, nome, firma, riga.descrittore);
                }
                false
            }
            Firma::SoloNome { ripiego } => ripiego.is_some_and(|suffisso| {
                estensione(nome).is_some_and(|ext| ext.eq_ignore_ascii_case(suffisso))
            }),
        };
        if corrisponde {
            return Some(riga.descrittore);
        }
    }
    None
}

#[cfg(test)]
mod tests {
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
}

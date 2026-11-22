//! Confine raw DBF: la decodifica permissiva interna di dbase non e' mai
//! l'autorita' per nomi, Character o numeri ASCII. Tutti sono verificati e
//! ricostruiti dai byte, prima dell'inferenza e prima di emettere una riga.
use super::{err, DbfExactIntegerRows, DbfFieldLayout};
use plenora_io_model::error_table::Situation;
use plenora_io_model::proposte::{PropostaCodifica, RagioneCodifica};
use plenora_io_model::{PlenoraIoError, PublicMessage, Result};
use shapefile::dbase::{FieldValue, Record};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Ascii,
    Latin1,
    AmbiguousAnsi,
    Encoded(&'static encoding_rs::Encoding),
}

/// Le codifiche fra cui chi legge puo' scegliere, nei nomi che l'opzione
/// `encoding` accetta e che le proposte di `io.inspect` usano. Tabella unica:
/// [`TextEncoding::da_nome`] e [`TextEncoding::nome`] la percorrono entrambi,
/// e la prova `ogni_nome_ammesso_fa_il_giro` verifica che sia completa.
pub const CODIFICHE_SCELTA: &[&str] = &[
    "utf-8",
    "iso-8859-1",
    "ascii",
    "windows-1250",
    "windows-1251",
    "windows-1252",
    "windows-1253",
    "windows-1254",
    "windows-1255",
    "windows-1256",
    "windows-1257",
    "windows-1258",
];

/// Quanti record si esaminano, al massimo, per le candidate: oltre, il
/// costo cresce e il verdetto non cambia, perche' una codifica che decodifica
/// diecimila record di testo decodifica quasi certamente anche l'undicimila.
/// Un `row_limit` piu' basso lo abbassa.
const RECORD_ESAMINATI_PER_LE_CANDIDATE: u64 = 10_000;

impl TextEncoding {
    /// La codifica dal nome canonico dell'opzione `encoding`, se e' uno dei
    /// nomi ammessi.
    pub(super) fn da_nome(nome: &str) -> Option<Self> {
        Some(match nome {
            "utf-8" => Self::Encoded(encoding_rs::UTF_8),
            "iso-8859-1" => Self::Latin1,
            "ascii" => Self::Ascii,
            altro => Self::windows(altro.strip_prefix("windows-")?).ok()?,
        })
    }

    /// Il nome canonico, quello che [`CODIFICHE_SCELTA`] elenca. `None` per
    /// l'ANSI ambiguo dell'LDID `0x57`, che non e' una codifica ma due.
    pub(super) fn nome(self) -> Option<&'static str> {
        match self {
            Self::Ascii => Some("ascii"),
            Self::Latin1 => Some("iso-8859-1"),
            Self::AmbiguousAnsi => None,
            Self::Encoded(encoding) if encoding == encoding_rs::UTF_8 => Some("utf-8"),
            Self::Encoded(_) => CODIFICHE_SCELTA
                .iter()
                .copied()
                .find(|nome| Self::da_nome(nome) == Some(self)),
        }
    }

    /// La codifica del DBF: la **scelta** di chi legge se c'e', altrimenti il
    /// `.cpg`, altrimenti l'LDID dell'header.
    ///
    /// La scelta vince sul file. Non e' la regola di `--assume-crs`, che
    /// contraddetto dal `.prj` e' un errore: un CRS sbagliato produce
    /// coordinate giuste in un posto sbagliato, in silenzio, mentre una
    /// codifica sbagliata produce testo visibilmente sbagliato, e la scelta
    /// nasce proprio dall'aver visto che il `.cpg` o l'LDID lo producono.
    pub(super) fn from_path(path: &Path, scelta: Option<&str>) -> Result<Self> {
        if let Some(nome) = scelta {
            return Self::da_nome(nome).ok_or_else(|| {
                Situation::InvalidConfiguration.error_with(&PublicMessage::Curated(
                    "shp: encoding non e' una codifica ammessa",
                ))
            });
        }
        let mut header = [0; 32];
        File::open(path)
            .map_err(|_| codepage_error())?
            .read_exact(&mut header)
            .map_err(|_| codepage_error())?;
        let cpg = match File::open(plenora_io_core::dataset_files::companion(path, "cpg")?) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(129)
                    .read_to_end(&mut bytes)
                    .map_err(|_| codepage_error())?;
                if bytes.len() > 128 {
                    return Err(codepage_error());
                }
                Some(String::from_utf8(bytes).map_err(|_| codepage_error())?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(codepage_error()),
        };
        if let Some(cpg) = cpg {
            if cpg.trim().trim_start_matches('\u{feff}').trim().is_empty() {
                return Err(err(&PublicMessage::Curated("DBF: .cpg vuoto; fornire una codepage supportata oppure rimuoverlo per usare LDID")));
            }
            let declared = match cpg
                .trim()
                .trim_start_matches('\u{feff}')
                .trim()
                .to_ascii_uppercase()
                .split_ascii_whitespace()
                .collect::<String>()
                .as_str()
            {
                "UTF-8" | "UTF8" | "65001" => Ok(Self::Encoded(encoding_rs::UTF_8)),
                "ISO-8859-1" | "LATIN1" | "8859-1" | "28591" => Ok(Self::Latin1),
                "ASCII" | "US-ASCII" | "20127" => Ok(Self::Ascii),
                name => {
                    let number = name
                        .strip_prefix("WINDOWS-")
                        .or_else(|| name.strip_prefix("CP"))
                        .or_else(|| name.strip_prefix("ANSI"))
                        .unwrap_or(name);
                    Self::windows(number)
                }
            }?;
            if !matches!(header[29], 0x00 | 0x57) && Self::from_ldid(header[29])? != declared {
                return Err(codepage_error());
            }
            return Ok(declared);
        }
        Self::from_ldid(header[29])
    }

    fn from_ldid(ldid: u8) -> Result<Self> {
        match ldid {
            // Nessuna codepage: solo ASCII e' non ambiguo.
            0x00 => Ok(Self::Ascii),
            0xf0 => Ok(Self::Encoded(encoding_rs::UTF_8)),
            // Latin-1 e Windows-1252 concordano fuori da 0x80..=0x9f.
            0x57 => Ok(Self::AmbiguousAnsi),
            0x03 => Self::windows("1252"),
            0xc8 => Self::windows("1250"),
            0xc9 => Self::windows("1251"),
            0xca => Self::windows("1254"),
            0xcb => Self::windows("1253"),
            _ => Err(codepage_error()),
        }
    }

    fn windows(number: &str) -> Result<Self> {
        Ok(Self::Encoded(match number {
            "1250" => encoding_rs::WINDOWS_1250,
            "1251" => encoding_rs::WINDOWS_1251,
            "1252" => encoding_rs::WINDOWS_1252,
            "1253" => encoding_rs::WINDOWS_1253,
            "1254" => encoding_rs::WINDOWS_1254,
            "1255" => encoding_rs::WINDOWS_1255,
            "1256" => encoding_rs::WINDOWS_1256,
            "1257" => encoding_rs::WINDOWS_1257,
            "1258" => encoding_rs::WINDOWS_1258,
            _ => return Err(codepage_error()),
        }))
    }

    pub(super) fn decode(self, bytes: &[u8]) -> Result<String> {
        match self {
            Self::Ascii if bytes.is_ascii() => Ok(bytes.iter().map(|b| char::from(*b)).collect()),
            Self::Ascii => Err(codepage_error()),
            Self::AmbiguousAnsi if bytes.iter().any(|b| (0x80..=0x9f).contains(b)) => {
                Err(codepage_error())
            }
            Self::Latin1 | Self::AmbiguousAnsi => {
                Ok(bytes.iter().map(|b| char::from(*b)).collect())
            }
            Self::Encoded(encoding)
                if encoding == encoding_rs::WINDOWS_1252
                    && bytes
                        .iter()
                        .any(|b| matches!(b, 0x81 | 0x8d | 0x8f | 0x90 | 0x9d)) =>
            {
                Err(codepage_error())
            }
            Self::Encoded(encoding) => encoding
                .decode_without_bom_handling_and_without_replacement(bytes)
                .map(Cow::into_owned)
                .ok_or_else(codepage_error),
        }
    }
}

/// L'unico errore di codifica del DBF: codepage che non si decide dal file,
/// o testo che la codepage decisa non decodifica esattamente. E' una riga
/// della tabella degli errori, non un messaggio locale, perche' il driver lo
/// riconosce ([`e_errore_di_codifica`]) e trasforma l'apertura in un layer
/// rifiutato con le candidate.
fn codepage_error() -> PlenoraIoError {
    let mut errore = Situation::DbfEncodingUndecidable.error();
    errore.driver = Some("shp".to_owned());
    errore
}

/// Vero se `errore` e' [`codepage_error`]: stessa riga della tabella, tutti
/// gli assi uguali. E' un confronto con la regola, non con un testo scritto
/// altrove: la regola e' una sola e vive qui accanto.
pub(super) fn e_errore_di_codifica(errore: &PlenoraIoError) -> bool {
    let regola = Situation::DbfEncodingUndecidable.rule();
    errore.code == regola.code
        && errore.category == regola.category
        && errore.phase == regola.phase
        && errore.message == regola.message
}

/// Le codifiche di [`CODIFICHE_SCELTA`] che decodificano **esattamente** i
/// nomi dei campi e i valori Character dei record esaminati.
///
/// Regola unica, per enumerazione della tabella: ogni candidata parte viva e
/// muore al primo byte che non decodifica. Se `ascii` sopravvive, il testo e'
/// tutto ASCII e ogni scelta darebbe lo stesso risultato: si propone solo
/// `ascii`. Altrimenti si propongono le sopravvissute nell'ordine della
/// tabella, e quella che il file dichiara (`.cpg` o LDID), se sopravvive, lo
/// dice nella ragione. `iso-8859-1` decodifica ogni byte e sopravvive sempre:
/// e' una candidata vera, e la lista lo dice.
///
/// Il DBF si legge dai byte, senza `dbase`: la crate pretende nomi
/// decodificabili, che qui sono proprio cio' che non si e' saputo decodificare.
///
/// # Errors
///
/// [`codepage_error`] se l'header o i descrittori non si leggono.
pub(super) fn candidati_codifica(
    path: &Path,
    row_limit: Option<u64>,
) -> Result<Vec<PropostaCodifica>> {
    let mut file = BufReader::new(File::open(path).map_err(|_| codepage_error())?);
    let mut header = [0_u8; 32];
    file.read_exact(&mut header).map_err(|_| codepage_error())?;
    let record_count = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let header_length = usize::from(u16::from_le_bytes([header[8], header[9]]));
    let record_length = usize::from(u16::from_le_bytes([header[10], header[11]]));
    // I descrittori, fino al terminatore `0x0D`; il backlink di Visual FoxPro
    // viene dopo il terminatore e non si raggiunge.
    let mut descrittori: Vec<(Vec<u8>, u8, usize)> = Vec::new();
    let mut posizione = 32_usize;
    while posizione.saturating_add(32) <= header_length {
        let mut descrittore = [0_u8; 32];
        file.read_exact(&mut descrittore)
            .map_err(|_| codepage_error())?;
        if descrittore[0] == 0x0d {
            break;
        }
        let fine = descrittore[..11]
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(11);
        descrittori.push((
            descrittore[..fine].to_vec(),
            descrittore[11],
            usize::from(descrittore[16]),
        ));
        posizione += 32;
    }
    let candidate: Vec<TextEncoding> = CODIFICHE_SCELTA
        .iter()
        .filter_map(|nome| TextEncoding::da_nome(nome))
        .collect();
    let mut vive = vec![true; candidate.len()];
    let esamina = |byte: &[u8], vive: &mut [bool]| {
        for (indice, codifica) in candidate.iter().enumerate() {
            if vive[indice] && codifica.decode(byte).is_err() {
                vive[indice] = false;
            }
        }
    };
    for (nome, _, _) in &descrittori {
        esamina(nome, &mut vive);
    }
    let da_esaminare = u64::from(record_count)
        .min(row_limit.unwrap_or(RECORD_ESAMINATI_PER_LE_CANDIDATE))
        .min(RECORD_ESAMINATI_PER_LE_CANDIDATE);
    if record_length > 0
        && file
            .seek(SeekFrom::Start(header_length as u64))
            .is_ok()
    {
        let mut record = vec![0_u8; record_length];
        for _ in 0..da_esaminare {
            if vive.iter().all(|vivo| !vivo) || file.read_exact(&mut record).is_err() {
                // Nessuna candidata, o DBF piu' corto dell'header: le
                // candidate restano quelle decise sui byte letti finora.
                break;
            }
            let mut offset = 1_usize;
            for (_, tipo, larghezza) in &descrittori {
                let Some(fine) = offset
                    .checked_add(*larghezza)
                    .filter(|fine| *fine <= record.len())
                else {
                    break;
                };
                if *tipo == b'C' {
                    let raw = &record[offset..fine];
                    let fine_testo = raw
                        .iter()
                        .rposition(|b| *b != 0 && *b != b' ')
                        .map_or(0, |indice| indice + 1);
                    esamina(&raw[..fine_testo], &mut vive);
                }
                offset = fine;
            }
        }
    }
    // Quella che il file dichiara, se si decide: `.cpg` o LDID. L'ANSI ambiguo
    // dell'LDID `0x57` e' Windows per il produttore che lo scrive.
    let dichiarata = match TextEncoding::from_path(path, None) {
        Ok(TextEncoding::AmbiguousAnsi) => TextEncoding::da_nome("windows-1252"),
        Ok(codifica) => Some(codifica),
        Err(_) => None,
    };
    let ragione = |codifica: TextEncoding| {
        if dichiarata == Some(codifica) {
            RagioneCodifica::Declared
        } else {
            RagioneCodifica::ExactDecode
        }
    };
    let proposta = |codifica: TextEncoding| {
        codifica.nome().map(|nome| PropostaCodifica {
            encoding: nome.to_owned(),
            reason: ragione(codifica),
        })
    };
    if let Some(indice) = candidate.iter().position(|c| *c == TextEncoding::Ascii) {
        if vive[indice] {
            return Ok(proposta(TextEncoding::Ascii).into_iter().collect());
        }
    }
    Ok(candidate
        .iter()
        .zip(&vive)
        .filter(|(codifica, vivo)| **vivo && **codifica != TextEncoding::Ascii)
        .filter_map(|(codifica, _)| proposta(*codifica))
        .collect())
}

#[cfg(test)]
mod prove_delle_codifiche {
    use super::{TextEncoding, CODIFICHE_SCELTA};

    #[test]
    fn ogni_nome_ammesso_fa_il_giro() {
        for nome in CODIFICHE_SCELTA {
            let codifica = TextEncoding::da_nome(nome).expect("nome ammesso");
            assert_eq!(codifica.nome(), Some(*nome), "{nome}");
        }
        assert_eq!(TextEncoding::da_nome("latin1"), None);
        assert_eq!(TextEncoding::AmbiguousAnsi.nome(), None);
    }
}

pub fn restore_names(
    path: &Path,
    fields: &mut [DbfFieldLayout],
    encoding: TextEncoding,
) -> Result<()> {
    let mut file = File::open(path).map_err(|_| codepage_error())?;
    file.seek(SeekFrom::Start(32))
        .map_err(|_| codepage_error())?;
    let mut seen = BTreeSet::new();
    for field in fields {
        let mut descriptor = [0; 32];
        file.read_exact(&mut descriptor)
            .map_err(|_| codepage_error())?;
        let end = descriptor[..11].iter().position(|b| *b == 0).unwrap_or(11);
        let name = encoding.decode(&descriptor[..end])?;
        if name.is_empty() || !seen.insert(name.to_ascii_uppercase()) {
            return Err(err(&PublicMessage::Curated(
                "DBF: nomi campo vuoti o duplicati",
            )));
        }
        field.name = name;
    }
    Ok(())
}

pub fn reader(
    path: &Path,
) -> std::result::Result<shapefile::dbase::Reader<BufReader<File>>, shapefile::dbase::Error> {
    shapefile::dbase::ReaderBuilder::new()
        // I risultati Character e i nomi vengono sostituiti dai byte originali.
        // La scelta esplicita evita fallback diversi secondo le feature dbase.
        .with_encoding(shapefile::dbase::encoding::UnicodeLossy)
        .with_options(
            shapefile::dbase::ReadingOptions::default()
                .character_trim(shapefile::dbase::TrimOption::End),
        )
        .open(path)
}

/// Forma decimale canonica (segno, cifre significative, esponente). Nessuna
/// conversione numerica delle cifre: funziona anche oltre i128 e con esponenti.
fn decimal_key(text: &str) -> Option<(bool, String, i32)> {
    let negative = text.starts_with('-');
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    let mut parts = unsigned.split(['e', 'E']);
    let mantissa = parts.next()?;
    let exponent = parts
        .next()
        .map_or(Some(0), |part| part.parse::<i32>().ok())?;
    if parts.next().is_some() {
        return None;
    }
    let mut digits = String::new();
    let mut scale = 0_i32;
    let mut dot = false;
    for byte in mantissa.bytes() {
        match byte {
            b'.' if !dot => dot = true,
            b'0'..=b'9' => {
                digits.push(char::from(byte));
                if dot {
                    scale = scale.checked_add(1)?;
                }
            }
            _ => return None,
        }
    }
    if digits.is_empty() {
        return None;
    }
    let mut digits = digits.trim_start_matches('0').to_owned();
    let mut exponent = exponent.checked_sub(scale)?;
    while digits.ends_with('0') {
        digits.pop();
        exponent = exponent.checked_add(1)?;
    }
    if digits.is_empty() {
        exponent = 0;
    }
    Some((negative, digits, exponent))
}

fn numeric(raw: &[u8]) -> Result<Option<f64>> {
    let invalid = || {
        err(&PublicMessage::Curated(
            "DBF: numero non rappresentabile senza perdita decimale",
        ))
    };
    let text = std::str::from_utf8(raw)
        .map_err(|_| invalid())?
        .trim_matches(' ');
    if text.is_empty() || text.bytes().all(|b| b == b'*') {
        return Ok(None);
    }
    let value = text.parse::<f64>().map_err(|_| invalid())?;
    let original = decimal_key(text).ok_or_else(invalid)?;
    if !value.is_finite() || Some(original) != decimal_key(&value.to_string()) {
        return Err(invalid());
    }
    Ok(Some(value))
}

impl DbfExactIntegerRows {
    fn raw_value(&self, field: &DbfFieldLayout) -> Result<Option<FieldValue>> {
        let end = field
            .offset
            .checked_add(field.width)
            .ok_or_else(|| err(&PublicMessage::Curated("overflow offset campo DBF")))?;
        let raw = self
            .buffer
            .get(field.offset..end)
            .ok_or_else(|| err(&PublicMessage::Curated("campo DBF fuori dal record")))?;
        match field.field_type {
            b'C' => {
                let end = raw.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
                let raw = &raw[..end];
                if raw.contains(&0) {
                    return Err(err(&PublicMessage::Curated("DBF: NUL in campo Character")));
                }
                let text = self.layout.encoding.decode(raw)?;
                let text = text.trim_end_matches(' ');
                Ok(Some(FieldValue::Character(
                    (!text.is_empty()).then(|| text.to_owned()),
                )))
            }
            b'N' | b'F' if field.exact_integer_slot.is_none() => {
                numeric(raw).map(|number| Some(FieldValue::Numeric(number)))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn validate_raw_fields(&self) -> Result<()> {
        for field in &self.layout.fields {
            self.raw_value(field)?;
        }
        Ok(())
    }

    pub(super) fn restore_fields(&self, record: &mut Record) -> Result<()> {
        // Ricostruire evita sovrascritture durante la rinomina fra nomi
        // provvisori e definitivi. leggi_descrittori_dbf verifica i primi,
        // restore_names verifica anche l'unicita' dei nomi esatti.
        let mut restored = Record::default();
        for field in &self.layout.fields {
            let value = self
                .raw_value(field)?
                .or_else(|| record.get(&field.source_name).cloned())
                .ok_or_else(|| err(&PublicMessage::Curated("DBF: campo dichiarato assente")))?;
            restored.insert(field.name.clone(), value);
        }
        *record = restored;
        Ok(())
    }
}

#[cfg(test)]
mod cpg_alias_tests;

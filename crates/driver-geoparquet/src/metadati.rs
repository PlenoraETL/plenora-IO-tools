//! Valida integralmente i metadati geo per le versioni 1.0.0 e 1.1.0.
//!
//! Distingue documenti non
//! conformi (`Format`) da versioni o semantiche valide non supportate (`Unsupported`), evitando di
//! interpretare GeoArrow come WKB o bordi sferici come planari.

use std::collections::BTreeMap;

use plenora_io_model::contract::{CoordinateDimensions, GeometryType};
use plenora_io_model::{NumeroStrutturale, PlenoraIoError, PublicMessage, Result};

/// Le versioni di `GeoParquet` che questa libreria legge, per intero.
///
/// Vengono dal modulo che porta gli schemi: `"version"` e' un `const` negli
/// schemi ufficiali, e queste sono le due versioni per cui un validatore e'
/// incorporato. Riscriverle qui vorrebbe dire avere due elenchi da tenere
/// allineati a mano.
pub use crate::schema_ufficiale::VERSIONI_SUPPORTATE;

/// Le codifiche native introdotte da `GeoParquet` 1.1.
///
/// Sono valide, e questa libreria non ne implementa la semantica: decodificarle
/// come WKB darebbe dati sbagliati in silenzio, che e' peggio del non leggerle.
const CODIFICHE_NATIVE: [&str; 6] = [
    "point",
    "linestring",
    "polygon",
    "multipoint",
    "multilinestring",
    "multipolygon",
];

/// I nomi di tipo geometrico ammessi in `geometry_types`, senza suffisso.
const NOMI_DI_TIPO: [(&str, GeometryType); 7] = [
    ("Point", GeometryType::Point),
    ("LineString", GeometryType::LineString),
    ("Polygon", GeometryType::Polygon),
    ("MultiPoint", GeometryType::MultiPoint),
    ("MultiLineString", GeometryType::MultiLineString),
    ("MultiPolygon", GeometryType::MultiPolygon),
    ("GeometryCollection", GeometryType::GeometryCollection),
];

/// Ammette solo dimensionalità XY e Z per i tipi geometrici degli schemi ufficiali 1.0.0 e
/// 1.1.0. Le etichette M e ZM sono rifiutate sia in lettura sia in scrittura.
const SUFFISSI: [(&str, CoordinateDimensions); 2] = [
    (" Z", CoordinateDimensions::Xyz),
    ("", CoordinateDimensions::Xy),
];

/// Gli spigoli del `covering.bbox`, nell'ordine in cui il pruning li usa.
pub const SPIGOLI: [&str; 4] = ["xmin", "ymin", "xmax", "ymax"];

/// Un documento che non rispetta la specifica.
fn non_conforme(messaggio: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("geoparquet", messaggio)
}

/// Un documento corretto che chiede una semantica che non implementiamo.
fn non_supportata(messaggio: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::non_supportato_redatto(messaggio)
}

/// I bordi dichiarati da una colonna.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bordi {
    /// `planar`, o assente: e' il default della specifica.
    Planari,
}

/// L'orientamento degli anelli dichiarato da una colonna.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Orientamento {
    Antiorario,
}

/// CRS della colonna: assente significa CRS84, null significa mancante o sconosciuto, un
/// documento PROJJSON indica il CRS dichiarato.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Crs {
    /// Il campo non c'e': la specifica dice `OGC:CRS84`.
    Assente,
    /// Il campo c'e' e vale `null`: il CRS non e' dichiarato.
    Nullo,
    /// Documento PROJJSON con valore per la lettura e testo originale per la conservazione.
    Documento {
        valore: serde_json::Value,
        testo: String,
    },
}

/// I metadati `geo` di un file, validati.
///
/// La colonna primaria sta in un campo suo, e non dentro la mappa, perche' la
/// specifica pretende che esista e la validazione lo verifica: tenendola nella
/// mappa, ogni chiamante avrebbe dovuto trattare un `None` che non puo'
/// accadere, e un ramo impossibile non e' un controllo -- e' una promessa.
#[derive(Clone, Debug)]
pub struct MetadatiGeo {
    /// La versione dichiarata, gia' ristretta a `VERSIONI_SUPPORTATE`.
    pub versione: &'static str,
    pub nome_primaria: String,
    pub primaria: ColonnaGeo,
    /// Le altre colonne geometriche, validate come la prima.
    pub secondarie: BTreeMap<String, ColonnaGeo>,
}

/// I metadati di una colonna geometrica, validati.
#[derive(Clone, Debug)]
pub struct ColonnaGeo {
    /// Documento JSON originale della colonna per `geoparquet.column`, validato senza riscrivere
    /// chiavi o numeri.
    pub grezza: String,
    /// I tipi dichiarati. Puo' essere vuoto: la specifica lo ammette, e vuol
    /// dire «non vincolato», non «nessuna geometria».
    pub tipi: Vec<(GeometryType, CoordinateDimensions)>,
    /// Il `crs` dichiarato, nei suoi tre stati distinti.
    pub crs: Crs,
    pub bordi: Bordi,
    pub orientamento: Option<Orientamento>,
    pub bbox: Option<Vec<f64>>,
    /// Il numero, com'era scritto nel documento.
    pub epoch: Option<String>,
    /// Percorsi covering xmin/ymin/xmax/ymax: due segmenti per spigolo, il secondo uguale al suo
    /// nome. `None` se assente o in un documento 1.0.0.
    pub covering: Option<[Vec<String>; 4]>,
}

/// Analizza il documento `geo` di un file, per intero.
///
/// # Errors
///
/// `Format` se il documento non rispetta la specifica, `Unsupported` se chiede
/// una versione o una semantica che questa libreria non implementa.
pub fn analizza(grezzo: &str) -> Result<MetadatiGeo> {
    let documento: serde_json::Value = serde_json::from_str(grezzo).map_err(|_| {
        non_conforme(&PublicMessage::Curated(
            "metadato `geo` GeoParquet che non e' JSON",
        ))
    })?;
    let oggetto = documento.as_object().ok_or_else(|| {
        non_conforme(&PublicMessage::Curated(
            "metadato `geo` GeoParquet che non e' un oggetto",
        ))
    })?;

    // La versione decide **quale** schema e' l'autorita', quindi si legge
    // prima: senza, non si saprebbe contro cosa validare.
    let versione = versione(oggetto)?;

    // Da qui in poi ci sono due giudizi, e non sono lo stesso giudizio.
    //
    // Lo **schema ufficiale** dice se il documento e' conforme: e' l'autorita',
    // e il verdetto e' suo. La **lettura** trasforma il documento in una
    // struttura tipizzata, e sa dire con precisione che cosa non andava --
    // «manca uno spigolo del covering» invece di «non rispetta lo schema».
    //
    // Tenerli separati e' cio' che impedisce alla nostra prosa di diventare la
    // specifica. Le quattro combinazioni sono tutte trattate, e due di esse
    // sono divergenze che vale la pena poter vedere:
    //
    //   schema rifiuta + lettura rifiuta  -> il caso normale, e si da' il
    //                                        messaggio preciso;
    //   schema rifiuta + lettura accetta  -> la nostra regola e' piu' **larga**
    //                                        dello schema: vince lo schema, e
    //                                        il documento e' rifiutato lo stesso;
    //   schema accetta + lettura rifiuta  -> la nostra regola e' piu' **stretta**
    //                                        dello schema. Rifiutiamo, perche'
    //                                        non sappiamo costruire la struttura,
    //                                        e il messaggio lo dice;
    //   accettano entrambi                -> si legge.
    let esito_schema = crate::schema_ufficiale::valida(&documento, versione);

    let testi = testi_dei_crs(grezzo);
    match (esito_schema, leggi(oggetto, versione, &testi)) {
        (Ok(()), letto) => letto,
        (Err(dello_schema), Err(preciso)) => {
            // Il verdetto e' dello schema, la ragione e' la nostra: e' il caso
            // in cui i due giudizi coincidono, che e' il caso normale.
            let _ = dello_schema;
            Err(preciso)
        }
        (Err(dello_schema), Ok(_)) => Err(dello_schema),
    }
}

/// Legge un documento gia' conforme, e ne costruisce la struttura tipizzata.
fn leggi(
    oggetto: &serde_json::Map<String, serde_json::Value>,
    versione: &'static str,
    testi: &BTreeMap<String, TestiGrezzi>,
) -> Result<MetadatiGeo> {
    let colonna_primaria = stringa_obbligatoria(oggetto, "primary_column")?;

    let colonne_grezze = oggetto
        .get("columns")
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "metadato `geo` GeoParquet senza il campo obbligatorio",
                "columns",
            ))
        })?
        .as_object()
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "metadato `geo` GeoParquet con un campo che non e' un oggetto",
                "columns",
            ))
        })?;

    let grezza_primaria = colonne_grezze.get(&colonna_primaria).ok_or_else(|| {
        non_conforme(&PublicMessage::Curated(
            "metadato `geo` GeoParquet in cui `primary_column` non compare fra `columns`",
        ))
    })?;
    let primaria = colonna(grezza_primaria, versione, testi.get(&colonna_primaria))?;

    let mut secondarie = BTreeMap::new();
    for (nome, grezza) in colonne_grezze {
        if nome == &colonna_primaria {
            continue;
        }
        secondarie.insert(nome.clone(), colonna(grezza, versione, testi.get(nome))?);
    }

    Ok(MetadatiGeo {
        versione,
        nome_primaria: colonna_primaria,
        primaria,
        secondarie,
    })
}

/// I testi di `crs` e `epoch` di una colonna, com'erano nel documento.
#[derive(Default)]
struct TestiGrezzi {
    colonna: String,
    crs: Option<String>,
    /// Numero dell’epoca conservato byte per byte, senza conversione in `f64`.
    epoch: Option<String>,
}

/// I testi dei campi `crs` ed `epoch` di ogni colonna, com'e' nel documento.
///
/// Si legge con `RawValue`, che conserva i byte del valore: chiavi, spazi e
/// numeri restano quelli del file. Le chiavi ripetute valgono come in
/// `serde_json::Value` (l'ultima), cosi' il testo e il valore che si leggono
/// sono dello stesso campo. Un documento che non si legge cosi' non ha testi:
/// la validazione lo rifiuta comunque, e qui non si decide niente.
fn testi_dei_crs(grezzo: &str) -> BTreeMap<String, TestiGrezzi> {
    use serde_json::value::RawValue;
    let mut testi = BTreeMap::new();
    let Ok(radice) = serde_json::from_str::<BTreeMap<String, &RawValue>>(grezzo) else {
        return testi;
    };
    let Some(colonne) = radice
        .get("columns")
        .and_then(|c| serde_json::from_str::<BTreeMap<String, &RawValue>>(c.get()).ok())
    else {
        return testi;
    };
    for (nome, colonna) in colonne {
        let Ok(campi) = serde_json::from_str::<BTreeMap<String, &RawValue>>(colonna.get()) else {
            continue;
        };
        let del_campo = |campo: &str| campi.get(campo).map(|valore| valore.get().to_owned());
        testi.insert(
            nome,
            TestiGrezzi {
                colonna: colonna.get().to_owned(),
                crs: del_campo("crs"),
                epoch: del_campo("epoch"),
            },
        );
    }
    testi
}

/// Il testo del `crs` della colonna primaria di un documento `geo`, per
/// confrontare due documenti: vuoto se la colonna lo omette (nessun valore JSON
/// e' vuoto), `None` se il documento non si legge.
pub fn crs_della_primaria(grezzo: &str) -> Option<String> {
    use serde_json::value::RawValue;
    let radice = serde_json::from_str::<BTreeMap<String, &RawValue>>(grezzo).ok()?;
    let primaria: String = serde_json::from_str(radice.get("primary_column")?.get()).ok()?;
    let testi = testi_dei_crs(grezzo);
    // Motivo fallback: Assenza del valore opzionale: usa la rappresentazione vuota del tipo.
    Some(testi.get(&primaria)?.crs.clone().unwrap_or_default())
}

/// La versione dichiarata, ristretta ai due valori degli schemi ufficiali.
fn versione(oggetto: &serde_json::Map<String, serde_json::Value>) -> Result<&'static str> {
    let dichiarata = stringa_obbligatoria(oggetto, "version")?;
    VERSIONI_SUPPORTATE
        .into_iter()
        .find(|supportata| *supportata == dichiarata)
        .ok_or_else(|| {
            // Non e' un formato invalido: e' un documento che si dichiara di
            // un'altra versione, e leggerlo con le regole di questa vorrebbe
            // dire applicargli regole che non sono le sue.
            non_supportata(&PublicMessage::CuratedPair(
                "versione GeoParquet non supportata: sono supportate",
                "1.0.0 e 1.1.0",
            ))
        })
}

/// Una stringa obbligatoria del documento.
fn stringa_obbligatoria(
    oggetto: &serde_json::Map<String, serde_json::Value>,
    campo: &'static str,
) -> Result<String> {
    let valore = oggetto.get(campo).ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "metadato `geo` GeoParquet senza il campo obbligatorio",
            campo,
        ))
    })?;
    valore
        .as_str()
        .filter(|testo| !testo.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "metadato `geo` GeoParquet con un campo che non e' una stringa non vuota",
                campo,
            ))
        })
}

/// I metadati di una colonna.
fn colonna(
    grezza: &serde_json::Value,
    versione: &'static str,
    testi: Option<&TestiGrezzi>,
) -> Result<ColonnaGeo> {
    let oggetto = grezza.as_object().ok_or_else(|| {
        non_conforme(&PublicMessage::Curated(
            "colonna GeoParquet che non e' un oggetto",
        ))
    })?;

    encoding(oggetto, versione)?;
    let tipi = geometry_types(oggetto)?;
    let crs = crs(oggetto, testi.and_then(|testi| testi.crs.as_deref()))?;
    let bordi = bordi(oggetto)?;
    let orientamento = orientamento(oggetto)?;
    let bbox = bbox(oggetto)?;
    let epoch = epoch(oggetto, testi.and_then(|testi| testi.epoch.as_deref()))?;
    let covering = covering(oggetto, versione)?;
    // Il testo c'e' sempre: un documento che `Value` legge con la colonna come
    // oggetto lo legge anche `RawValue`. La guardia resta un rifiuto.
    let grezza = testi.map(|testi| testi.colonna.clone()).ok_or_else(|| {
        non_conforme(&PublicMessage::Curated(
            "colonna GeoParquet che non si legge come testo",
        ))
    })?;

    Ok(ColonnaGeo {
        grezza,
        tipi,
        crs,
        bordi,
        orientamento,
        bbox,
        epoch,
        covering,
    })
}

/// La codifica della colonna.
///
/// Solo `WKB` e' leggibile qui. Le codifiche native esistono da 1.1: in un
/// documento che si dichiara 1.0.0 non sono valide, in uno 1.1.0 sono valide e
/// non supportate -- ed e' la versione dichiarata a dire quale delle due cose
/// sono, che e' esattamente il servizio che quel campo rende.
fn encoding(
    oggetto: &serde_json::Map<String, serde_json::Value>,
    versione: &'static str,
) -> Result<()> {
    let dichiarata = stringa_obbligatoria(oggetto, "encoding")?;
    if dichiarata == "WKB" {
        return Ok(());
    }
    if versione == "1.1.0" && CODIFICHE_NATIVE.contains(&dichiarata.as_str()) {
        return Err(non_supportata(&PublicMessage::CuratedPair(
            "codifica nativa GeoParquet 1.1 non supportata: e' letta soltanto",
            "WKB",
        )));
    }
    Err(non_conforme(&PublicMessage::CuratedPair(
        "colonna GeoParquet con una codifica che la sua versione non ammette; e' letta soltanto",
        "WKB",
    )))
}

/// I tipi geometrici dichiarati.
///
/// Il campo e' obbligatorio; l'elenco puo' essere vuoto, e vuol dire «non
/// vincolato». Le etichette vengono da un insieme **chiuso**: prima venivano
/// filtrate con `filter_map`, cioe' un'etichetta che non si riconosceva
/// spariva e il contratto della colonna usciva piu' povero senza che nulla lo
/// dicesse.
fn geometry_types(
    oggetto: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<(GeometryType, CoordinateDimensions)>> {
    let valore = oggetto.get("geometry_types").ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet senza il campo obbligatorio",
            "geometry_types",
        ))
    })?;
    let elenco = valore.as_array().ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet con un campo che non e' un elenco",
            "geometry_types",
        ))
    })?;

    let mut tipi = Vec::with_capacity(elenco.len());
    for voce in elenco {
        let etichetta = voce.as_str().ok_or_else(|| {
            non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un `geometry_types` che non e' una stringa",
            ))
        })?;
        let letto = etichetta_di_tipo(etichetta).ok_or_else(|| {
            non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un tipo geometrico che non appartiene alla specifica",
            ))
        })?;
        // `uniqueItems: true`. La prima stesura deduplicava in silenzio, cioe'
        // accettava un documento che lo schema rifiuta e ne nascondeva la
        // ragione: chi lo ha scritto continuava a scriverlo.
        if tipi.contains(&letto) {
            return Err(non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un tipo geometrico ripetuto in `geometry_types`",
            )));
        }
        tipi.push(letto);
    }
    Ok(tipi)
}

/// Un'etichetta di tipo, dall'insieme chiuso.
#[must_use]
pub fn etichetta_di_tipo(etichetta: &str) -> Option<(GeometryType, CoordinateDimensions)> {
    for (suffisso, dimensioni) in SUFFISSI {
        let Some(nome) = etichetta.strip_suffix(suffisso) else {
            continue;
        };
        if let Some((_, tipo)) = NOMI_DI_TIPO.iter().find(|(atteso, _)| *atteso == nome) {
            return Some((*tipo, dimensioni));
        }
    }
    None
}

/// Il `crs` della colonna, nei suoi tre stati.
///
/// Lo schema dice `oneOf: [PROJJSON, null]`, e il campo e' opzionale: assente,
/// `null` e documento sono tre cose diverse, e la differenza fra le prime due
/// e' quella che il driver sbagliava.
fn crs(oggetto: &serde_json::Map<String, serde_json::Value>, testo: Option<&str>) -> Result<Crs> {
    let Some(valore) = oggetto.get("crs") else {
        return Ok(Crs::Assente);
    };
    if valore.is_null() {
        return Ok(Crs::Nullo);
    }
    if valore.is_object() {
        let testo = testo.ok_or_else(|| {
            non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un `crs` il cui testo non si rilegge",
            ))
        })?;
        return Ok(Crs::Documento {
            valore: valore.clone(),
            testo: testo.to_owned(),
        });
    }
    Err(non_conforme(&PublicMessage::Curated(
        "colonna GeoParquet con un `crs` che non e' ne' un oggetto PROJJSON ne' null",
    )))
}

/// I bordi della colonna.
fn bordi(oggetto: &serde_json::Map<String, serde_json::Value>) -> Result<Bordi> {
    let Some(valore) = oggetto.get("edges") else {
        return Ok(Bordi::Planari);
    };
    let dichiarati = valore.as_str().ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet con un campo che non e' una stringa",
            "edges",
        ))
    })?;
    match dichiarati {
        "planar" => Ok(Bordi::Planari),
        // Validi, e non implementati: i bordi sferici non sono una nota di
        // stile, cambiano il significato geometrico dei dati.
        "spherical" => Err(non_supportata(&PublicMessage::CuratedPair(
            "bordi sferici GeoParquet non supportati: sono letti soltanto i bordi",
            "planar",
        ))),
        _ => Err(non_conforme(&PublicMessage::Curated(
            "colonna GeoParquet con `edges` fuori dall'insieme della specifica",
        ))),
    }
}

/// L'orientamento degli anelli.
///
/// La specifica ne ammette un valore solo. Il driver non riordina gli anelli --
/// il WKB passa cosi' com'e' -- quindi il campo si valida e si conserva, non si
/// onora: dichiararlo onorato sarebbe una garanzia che nessuno mantiene.
fn orientamento(
    oggetto: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<Orientamento>> {
    let Some(valore) = oggetto.get("orientation") else {
        return Ok(None);
    };
    let dichiarato = valore.as_str().ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet con un campo che non e' una stringa",
            "orientation",
        ))
    })?;
    if dichiarato == "counterclockwise" {
        Ok(Some(Orientamento::Antiorario))
    } else {
        Err(non_conforme(&PublicMessage::Curated(
            "colonna GeoParquet con `orientation` fuori dall'insieme della specifica",
        )))
    }
}

/// Il `bbox` della colonna: quattro numeri, o sei con la quota.
fn bbox(oggetto: &serde_json::Map<String, serde_json::Value>) -> Result<Option<Vec<f64>>> {
    let Some(valore) = oggetto.get("bbox") else {
        return Ok(None);
    };
    let elenco = valore.as_array().ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet con un campo che non e' un elenco",
            "bbox",
        ))
    })?;
    if elenco.len() != 4 && elenco.len() != 6 {
        return Err(non_conforme(&PublicMessage::CuratedBetween(
            "colonna GeoParquet con un `bbox` che non ha",
            NumeroStrutturale::Limite(4),
            "ne'",
            NumeroStrutturale::Limite(6),
        )));
    }

    let mut numeri = Vec::with_capacity(elenco.len());
    for voce in elenco {
        // `is_finite` non serve, e tenerlo sarebbe una guardia che non puo'
        // scattare: JSON non sa scrivere un infinito, e `serde_json` rifiuta
        // da se' i letterali che traboccherebbero in `f64` -- `1e400` non
        // arriva mai qui, il documento e' gia' stato respinto come non-JSON.
        // La sonda `json_non_sa_esprimere_un_numero_non_finito` fissa questo
        // fatto della dipendenza, cosi' il giorno in cui cambiasse sarebbe
        // rossa invece che silenziosa.
        let letto = voce.as_f64().ok_or_else(|| {
            non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un `bbox` che contiene un valore che non e' un numero",
            ))
        })?;
        numeri.push(letto);
    }

    // Il minimo **puo'** superare il massimo, e lo schema non lo vieta: un
    // riquadro che attraversa l'antimeridiano si scrive proprio cosi'. La
    // prima stesura lo rifiutava, cioe' dichiarava non conforme un documento
    // che la specifica accetta -- una divergenza nostra nel verso del rifiuto,
    // che e' comunque una divergenza.
    //
    // Cio' che quel riquadro non e' e' **usabile per il pruning** con la
    // semplice intersezione di rettangoli: `interpretabile_per_il_pruning` lo
    // dice al chiamante, che spegne il pruning invece di rifiutare il file.
    Ok(Some(numeri))
}

/// L'epoca delle coordinate: un numero, restituito con il suo testo.
fn epoch(
    oggetto: &serde_json::Map<String, serde_json::Value>,
    testo: Option<&str>,
) -> Result<Option<String>> {
    let Some(valore) = oggetto.get("epoch") else {
        return Ok(None);
    };
    valore
        .is_number()
        .then_some(testo)
        .flatten()
        .map(|testo| Some(testo.to_owned()))
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "colonna GeoParquet con un campo che non e' un numero",
                "epoch",
            ))
        })
}

/// In `GeoParquet` 1.1.0 ogni spigolo del covering è un percorso di due segmenti, con il nome dello
/// spigolo al secondo posto.
///
/// In 1.0.0 `covering` è una proprietà aggiuntiva senza significato,
/// ignorata senza validazione; le colonne senza covering restano dati utente.
fn covering(
    oggetto: &serde_json::Map<String, serde_json::Value>,
    versione: &'static str,
) -> Result<Option<[Vec<String>; 4]>> {
    let Some(valore) = oggetto.get("covering") else {
        return Ok(None);
    };
    if versione != "1.1.0" {
        return Ok(None);
    }
    let covering = valore.as_object().ok_or_else(|| {
        non_conforme(&PublicMessage::CuratedPair(
            "colonna GeoParquet con un campo che non e' un oggetto",
            "covering",
        ))
    })?;
    // `required: ["bbox"]`: un covering senza `bbox` non e' conforme. La prima
    // stesura lo accettava dicendo che «la specifica non chiude l'insieme delle
    // chiavi di covering» -- vero per le chiavi in piu', falso per quella che
    // manca.
    let riquadro = covering
        .get("bbox")
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "colonna GeoParquet con un `covering` senza il campo obbligatorio",
                "bbox",
            ))
        })?
        .as_object()
        .ok_or_else(|| {
            non_conforme(&PublicMessage::CuratedPair(
                "colonna GeoParquet con un campo che non e' un oggetto",
                "covering.bbox",
            ))
        })?;

    let mut percorsi: [Vec<String>; 4] = [const { Vec::new() }; 4];
    for (posizione, spigolo) in SPIGOLI.into_iter().enumerate() {
        let segmenti = riquadro
            .get(spigolo)
            .ok_or_else(|| {
                non_conforme(&PublicMessage::Curated(
                    "colonna GeoParquet con un `covering.bbox` a cui manca uno spigolo",
                ))
            })?
            .as_array()
            .ok_or_else(|| {
                non_conforme(&PublicMessage::Curated(
                    "colonna GeoParquet con uno spigolo di `covering.bbox` che non e' un percorso",
                ))
            })?;
        if segmenti.len() != 2 {
            return Err(non_conforme(&PublicMessage::CuratedWith(
                "colonna GeoParquet con uno spigolo di `covering.bbox` i cui segmenti non sono",
                NumeroStrutturale::Limite(2),
            )));
        }
        let colonna = segmenti[0]
            .as_str()
            .filter(|testo| !testo.is_empty())
            .ok_or_else(|| {
                non_conforme(&PublicMessage::Curated(
                    "colonna GeoParquet con un `covering.bbox` il cui primo segmento non e' un nome",
                ))
            })?;
        // Il secondo segmento e' `const`: deve essere **quello** spigolo.
        if segmenti[1].as_str() != Some(spigolo) {
            return Err(non_conforme(&PublicMessage::Curated(
                "colonna GeoParquet con un `covering.bbox` il cui secondo segmento non nomina il proprio spigolo",
            )));
        }
        percorsi[posizione] = vec![colonna.to_owned(), spigolo.to_owned()];
    }
    Ok(Some(percorsi))
}

/// Un `bbox` di colonna si puo' usare per il pruning con la sola intersezione?
///
/// No, se un minimo supera il proprio massimo: il riquadro attraversa
/// l'antimeridiano, ed e' un documento **valido** che la semplice intersezione
/// di rettangoli interpreterebbe al contrario -- leggendo **meno** del dovuto,
/// che e' l'unico verso in cui il pruning non puo' sbagliare.
#[must_use]
pub fn interpretabile_per_il_pruning(riquadro: &[f64]) -> bool {
    let meta = riquadro.len() / 2;
    (0..meta).all(|asse| riquadro[asse] <= riquadro[asse + meta])
}

#[cfg(test)]
mod sonde;

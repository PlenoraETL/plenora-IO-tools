//! Proposte di `io.inspect`: cio' che il driver **sa suggerire** quando la
//! sorgente non basta a leggerla, e la stima delle righe che il formato porta.
//!
//! # Perche' esistono
//!
//! Fino alla 10.0.0 uno Shapefile senza `.prj`, un DBF con codepage ignota o
//! un CSV con geometria e senza `--assume-crs` fermavano `io.inspect` con lo
//! stesso errore che fermava `io.read`. Chi doveva chiedere all'utente «quale
//! CRS?», «quale codifica?», «quale colonna e' la geometria?» non aveva nulla
//! su cui costruire la domanda: ne' lo schema, ne' i candidati.
//!
//! Ora `io.inspect` descrive comunque il layer, lo dichiara non leggibile con
//! un codice stabile ([`crate::IoErrorCode::CrsRequired`], o
//! `DBF_ENCODING_REQUIRED`) e accanto mette **proposte**: candidati che il
//! driver ha verificato contro i byte del file, mai indovinati dal nome del
//! formato.
//!
//! # Che cosa una proposta **non** e'
//!
//! Non e' una decisione. Nessuna proposta viene applicata: il chiamante la
//! legge, la mostra, e la ripassa come opzione (`--assume-crs`, `--opt
//! encoding=`, `--opt wkt_column=`). Una lettura che scegliesse da sola
//! metterebbe in bocca al file un'affermazione che il file non fa.
//!
//! Ogni proposta porta la **ragione**, come vocabolario chiuso: chi
//! automatizza legge la ragione, chi legge a schermo legge il candidato.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Le proposte di un layer. Vuote per un layer che non ne ha bisogno.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposte {
    /// Candidati per `--assume-crs` quando la geometria e' senza CRS.
    pub crs: Vec<PropostaCrs>,
    /// Candidate per l'opzione `encoding` del DBF quando la codifica non si
    /// decide dai byte.
    pub dbf_encoding: Vec<PropostaCodifica>,
    /// Opzioni di formato che dichiarerebbero una geometria in una sorgente
    /// tabellare (CSV, XLSX) che non ne dichiara.
    pub geometry: Vec<PropostaGeometria>,
}

impl Proposte {
    #[must_use]
    pub const fn vuote(&self) -> bool {
        self.crs.is_empty() && self.dbf_encoding.is_empty() && self.geometry.is_empty()
    }
}

/// Un CRS candidato.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropostaCrs {
    /// Identificatore nella grafia da ripassare a `--assume-crs`.
    pub id: String,
    pub reason: RagioneCrs,
}

/// Perche' quel CRS e' candidato.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RagioneCrs {
    /// Il riquadro dichiarato dal formato sta in longitudine e latitudine
    /// (`[-180, 180] x [-90, 90]`), con coordinate finite. E' una condizione
    /// necessaria, non sufficiente: un proiettato con coordinate piccole la
    /// soddisfa, ed e' per questo che e' una proposta e non un'assunzione.
    GeographicExtent,
}

/// Una codifica candidata per il testo del DBF.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropostaCodifica {
    /// Nome canonico, lo stesso che l'opzione `encoding` accetta.
    pub encoding: String,
    pub reason: RagioneCodifica,
}

/// Perche' quella codifica e' candidata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RagioneCodifica {
    /// Il file la dichiara (LDID dell'header o `.cpg`) **e** decodifica
    /// esattamente nomi e valori Character esaminati.
    Declared,
    /// Decodifica esattamente nomi e valori Character esaminati, senza che il
    /// file la dichiari.
    ExactDecode,
}

/// Opzioni di formato che dichiarerebbero una geometria.
///
/// `options` e' pronta da ripassare come `format_options`: `{"wkt_column":
/// "geom"}` oppure `{"x_column": "lon", "y_column": "lat"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PropostaGeometria {
    pub options: BTreeMap<String, String>,
    pub reason: RagioneGeometria,
}

/// Perche' quelle colonne sono candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RagioneGeometria {
    /// Il nome della colonna e' uno di quelli che per convenzione portano una
    /// geometria **e** il tipo inferito e' compatibile (testo per il WKT,
    /// numero per le coordinate). I valori non sono stati interpretati.
    NameAndType,
}

/// Il numero di righe che il formato dichiara, prima di leggerle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigheStimate {
    pub rows: u64,
    pub source: FonteRighe,
}

/// Da dove viene il numero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FonteRighe {
    /// L'header del formato (il conteggio dei record del DBF, la lunghezza
    /// dello `.shx`). Comprende i record cancellati: e' un tetto, non il
    /// numero che `io.read` consegna.
    Header,
    /// I metadati del formato (il gruppo di righe di un Parquet, il conteggio
    /// che `OGR_L_GetFeatureCount` legge dal `FileGDB` senza scansione).
    Metadata,
    /// Un indice o un conteggio che il formato mantiene e che si legge senza
    /// percorrere le righe (`SELECT COUNT(*)` su una tabella `GeoPackage`).
    Index,
    /// Le righe accettate dopo una scansione completa all'apertura: e' il
    /// numero esatto che `io.read` consegna.
    Exact,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_proposte_vuote_si_serializzano_con_tre_elenchi_vuoti() {
        let json = serde_json::to_value(Proposte::default()).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"crs": [], "dbf_encoding": [], "geometry": []})
        );
        assert!(Proposte::default().vuote());
    }

    #[test]
    fn le_ragioni_viaggiano_in_snake_case() {
        let proposta = PropostaCrs {
            id: "EPSG:4326".to_owned(),
            reason: RagioneCrs::GeographicExtent,
        };
        assert_eq!(
            serde_json::to_value(&proposta).unwrap(),
            serde_json::json!({"id": "EPSG:4326", "reason": "geographic_extent"})
        );
        let righe = RigheStimate {
            rows: 7,
            source: FonteRighe::Header,
        };
        assert_eq!(
            serde_json::to_value(righe).unwrap(),
            serde_json::json!({"rows": 7, "source": "header"})
        );
        let geometria = PropostaGeometria {
            options: BTreeMap::from([
                ("x_column".to_owned(), "lon".to_owned()),
                ("y_column".to_owned(), "lat".to_owned()),
            ]),
            reason: RagioneGeometria::NameAndType,
        };
        let json = serde_json::to_value(&geometria).unwrap();
        assert_eq!(json["options"]["x_column"], "lon");
        assert_eq!(json["reason"], "name_and_type");
        let riletta: PropostaGeometria = serde_json::from_value(json).unwrap();
        assert_eq!(riletta, geometria);
    }
}

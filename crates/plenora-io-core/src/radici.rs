//! Definisce le radici dei dati e plugin dell’artefatto, da applicare all’ambiente e alle API
//! native: config option GDAL prima di `CPLFindFile` e `OSRSetPROJSearchPaths` per PROJ.
//!
//! Su Windows
//! il runtime C non vede `set_var`; per libxml2 manca un’API equivalente e il catalogo XML resta
//! inaccessibile per assenza del percorso di build, non per configurazione.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Una variabile e la directory che le corrisponde dentro l'artefatto.
pub struct Radice {
    /// Il nome della variabile d'ambiente, che e' anche quello della config
    /// option di GDAL: i due vocabolari coincidono per queste tre.
    pub variabile: &'static str,
    /// Il percorso, relativo alla radice dell'artefatto.
    pub relativo: &'static str,
}

/// Il piano, in una tabella sola.
///
/// Ciascuna di queste variabili e' cio' che rende ammissibile un percorso
/// assoluto cotto nei binari spediti, e nei lock e' scritta come tale. Le due
/// tabelle vanno lette insieme, e una sonda diventa rossa se divergono: se una
/// riga sparisse di qui, la classificazione di la' resterebbe verde affermando
/// una copertura che non c'e' piu'.
pub const RADICI: &[Radice] = &[
    Radice {
        variabile: "GDAL_DATA",
        relativo: "share/gdal",
    },
    Radice {
        variabile: "PROJ_DATA",
        relativo: "share/proj",
    },
    // `PROJ_LIB` e' il nome storico della stessa cosa: PROJ lo legge fino alla
    // 9.0 e `PROJ_DATA` dalla 9.1. Impostare entrambe non e' incertezza -- e'
    // che il nome e' cambiato -- e costa una riga.
    Radice {
        variabile: "PROJ_LIB",
        relativo: "share/proj",
    },
    Radice {
        variabile: "GDAL_DRIVER_PATH",
        relativo: "lib/gdalplugins",
    },
];

/// La riga che non passa dalle config option.
///
/// PROJ non legge la tabella di GDAL: le sue risorse si indirizzano con
/// `OSRSetPROJSearchPaths` e con nient'altro. Il nome sta qui, accanto alla
/// tabella, perche' chi applica il piano deve poter riconoscere **questa**
/// riga e trattarla a parte -- e perche' se la riga sparisse dalla tabella,
/// questa costante resterebbe a indicare qualcosa che non c'e' piu', e la
/// sonda che le confronta diventerebbe rossa.
pub const RADICE_DI_PROJ: &str = "PROJ_DATA";

/// La directory dei dati di PROJ dentro l'artefatto, se spedita.
///
/// Separata dal resto del piano perche' il suo destinatario e' un'altra API.
#[must_use]
pub fn proj_del_processo() -> Option<OsString> {
    piano_del_processo()
        .into_iter()
        .find(|(variabile, _)| *variabile == RADICE_DI_PROJ)
        .map(|(_, valore)| valore)
}

/// La variabile che si svuota invece di puntarla da qualche parte.
///
/// libxml2 consulta un catalogo per risolvere DTD ed entita' esterne, e il
/// default cotto dentro e' `/etc/xml/catalog` sotto il prefisso di costruzione.
/// A differenza delle altre questa e' raggiungibile: un GML o un KML in ingresso
/// con un `DOCTYPE` basta. Il vuoto e' la configurazione **voluta**, non un
/// ripiego -- l'artefatto non deve risolvere entita' esterne.
pub const CATALOGO_XML: &str = "XML_CATALOG_FILES";

/// La radice dell'artefatto, se il binario ne fa parte.
///
/// Non basta che esista una directory con il nome giusto: si pretende il layout
/// dichiarato -- il binario in `bin/`, e accanto `share/gdal` e `share/proj`.
///
/// La directory delle librerie **non** entra nel criterio: la mette ciascuna
/// piattaforma dove il proprio caricatore guarda -- `lib/` su Linux, dentro
/// `bin/` su Windows. Pretenderla era un criterio scritto guardando una
/// piattaforma sola, e rendeva irriconoscibile il layout dell'altra.
#[must_use]
pub fn radice_da(binario: &Path) -> Option<PathBuf> {
    let radice = binario.parent()?.parent()?;
    let completo =
        radice.join("share").join("gdal").is_dir() && radice.join("share").join("proj").is_dir();
    completo.then(|| radice.to_path_buf())
}

/// Le variabili da impostare, data la radice.
///
/// Separata dall'applicazione perche' cosi' e' verificabile senza toccare
/// l'ambiente del processo -- che e' globale, e in un test lo condividerebbe con
/// tutti gli altri.
#[must_use]
pub fn piano(radice: &Path) -> Vec<(&'static str, OsString)> {
    let mut piano: Vec<(&'static str, OsString)> = Vec::new();
    for r in RADICI {
        // Una variabile che punta a una directory non spedita sarebbe peggio del
        // default: il default almeno si riconosce come tale, mentre una nostra
        // variabile rotta si legge come una configurazione voluta.
        let assoluto = radice.join(r.relativo);
        if !assoluto.is_dir() {
            continue;
        }
        piano.push((r.variabile, assoluto.into_os_string()));
    }
    piano.push((CATALOGO_XML, OsString::new()));
    piano
}

/// Il piano per il binario in esecuzione, se sta dentro un artefatto.
///
/// Vuoto quando non ci sta: fuori da un artefatto -- un `cargo run` nell'albero
/// di sviluppo -- non c'e' niente da imporre, e l'ambiente resta l'unica fonte.
#[must_use]
pub fn piano_del_processo() -> Vec<(&'static str, OsString)> {
    let Ok(binario) = std::env::current_exe() else {
        // Senza sapere dove siamo non si puo' dedurre niente, e dedurre male
        // sarebbe peggio che lasciar stare.
        return Vec::new();
    };
    // Un'uscita anticipata, come la riga sopra, e non un `unwrap_or_default`
    // ne' un `map_or_else`. Il censimento dei fallback conta ogni `unwrap_or*`
    // perche' ciascuno e' un modo di non accorgersi di qualcosa, e qui non c'e'
    // niente da non accorgersi: fuori da un artefatto il vuoto e' la risposta
    // giusta, non un ripiego. Scriverla cosi' la dice, e lascia le due strade
    // alla stessa altezza dell'altra uscita di questa funzione.
    let Some(radice) = radice_da(&binario) else {
        return Vec::new();
    };
    piano(&radice)
}

#[cfg(test)]
mod tests;

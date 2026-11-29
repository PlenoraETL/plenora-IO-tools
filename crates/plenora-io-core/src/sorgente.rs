//! Sorgente unica: identita e contenuto viaggiano insieme fino al preflight.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Una sorgente di lettura: percorso, byte in memoria o voce di uno ZIP.
///
/// Gli archivi annidati si rappresentano e si rifiutano (`UNSUPPORTED`) con la
/// stessa regola in ogni superficie.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Sorgente {
    Path(PathBuf),
    Byte { nome: String, dati: Arc<[u8]> },
    Archivio { archivio: Box<Self>, voce: String },
}

macro_rules! da_percorso {
    ($($t:ty),+) => {$(
        impl From<$t> for Sorgente {
            fn from(path: $t) -> Self {
                Self::Path(PathBuf::from(path))
            }
        }
    )+};
}
da_percorso!(PathBuf, &Path, &PathBuf, String, &str, OsString, &OsStr);
impl Sorgente {
    /// Byte in memoria; `nome` decide il formato e il nome nella vista.
    #[must_use]
    pub fn byte(nome: impl Into<String>, dati: impl Into<Arc<[u8]>>) -> Self {
        Self::Byte {
            nome: nome.into(),
            dati: dati.into(),
        }
    }
    /// La voce `voce` di questo archivio.
    #[must_use]
    pub fn voce(self, voce: impl Into<String>) -> Self {
        Self::Archivio {
            archivio: Box::new(self),
            voce: voce.into(),
        }
    }
    /// Il nome logico: il percorso, il nome dei byte o la voce.
    #[must_use]
    pub fn nome(&self) -> &Path {
        match self {
            Self::Path(path) => path,
            Self::Byte { nome, .. } => Path::new(nome),
            Self::Archivio { voce, .. } => Path::new(voce),
        }
    }
}

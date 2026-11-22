//! Classificazione comune delle situazioni di errore del bordo I/O.
use crate::{
    ErrorCategory, ErrorPhase, IoErrorCode, PlenoraIoError, PublicMessage, RemoteEffect,
    RetryDisposition,
};

#[derive(Clone, Copy, Debug)]
pub struct ErrorRule {
    pub situation: Situation,
    pub category: ErrorCategory,
    pub phase: ErrorPhase,
    pub code: IoErrorCode,
    pub wire_code: &'static str,
    pub message: &'static str,
}

macro_rules! rules {
    ($(($s:ident, $c:ident, $p:ident, $i:ident, $w:literal, $m:expr)),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Situation { $($s),+ }
        pub const ERROR_RULES: &[ErrorRule] = &[$(Situation::$s.rule()),+];
        impl Situation {
            #[must_use]
            pub const fn rule(self) -> ErrorRule {
                match self { $(Self::$s => ErrorRule {
                    situation: self, category: ErrorCategory::$c,
                    phase: ErrorPhase::$p, code: IoErrorCode::$i, wire_code: $w, message: $m,
                }),+ }
            }
        }
    };
}

rules! {
    (MissingSource, NotFound, Read, Io, "SOURCE_NOT_FOUND", "sorgente o membro obbligatorio del dataset non trovato"),
    (InvalidContent, DataMapping, Read, Format, "FORMAT_ERROR", "contenuto del dataset vuoto o non valido"),
    (DirectoryInsteadOfFile, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "la sorgente deve essere un file, non una directory"),
    (InvalidConfiguration, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "configurazione non valida"),
    (MissingOptionColumn, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "colonna indicata nelle opzioni non presente"),
    (ContradictedCrs, Crs, Validate, Generic, "CRS_CONFLICT", "il CRS assunto contraddice quello dichiarato"),
    (MissingGeometry, Unsupported, Write, Capability, "UNSUPPORTED", "il formato di destinazione richiede una geometria"),
    (UnrepresentableWriteType, Unsupported, Write, Capability, "UNSUPPORTED", "tipo non rappresentabile nel formato di destinazione"),
    (UnrepresentableWriteValue, DataMapping, Write, Format, "FORMAT_ERROR", "valore non rappresentabile nel formato di destinazione"),
    (NonFiniteWriteValue, DataMapping, Write, Format, "FORMAT_ERROR", "valore non finito non rappresentabile in scrittura"),
    (ReadMemoryExceeded, ResourceLimit, Read, LimitExceeded, "LIMIT_EXCEEDED", crate::quota::Quota::MemoryBytes.rule().message),
    (IneffectiveCrsAssumption, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "--assume-crs senza effetto: il layer non contiene geometrie"),
    (MissingLayer, NotFound, Prepare, Generic, "NO_LAYER", "layer richiesto non presente"),
    (InvalidQuota, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "le quote devono essere positive e coerenti"),
    (InvalidSpillDirectory, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "PLENORA_SPILL_DIR non indica una directory utilizzabile"),
    (MissingWriteBackend, Unsupported, Write, Unsupported, "UNSUPPORTED", "scrittura FileGDB non disponibile: compilare con --features gdal-backend"),
    (InvalidArchive, DataMapping, Read, Format, "FORMAT_ERROR", "archivio ZIP non valido"),
    (ArchiveEntryMissing, NotFound, Read, Io, "SOURCE_NOT_FOUND", "voce dell'archivio non trovata"),
    (NonPortableSourceName, InvalidConfiguration, Validate, Generic, "CLI_USAGE", "nome di sorgente o di voce non portabile"),
    (NestedArchive, Unsupported, Read, Unsupported, "UNSUPPORTED", "archivio annidato non supportato"),
    (UnsupportedArchiveFeature, Unsupported, Read, Unsupported, "UNSUPPORTED", "ZIP cifrato o con metodo diverso da stored (0) e deflate (8)"),
    (AmbiguousArchiveNames, DataMapping, Read, Format, "FORMAT_ERROR", "nomi dell'archivio che il filesystem confonde"),
    (CrsRequired, Crs, Validate, CrsRequired, "CRS_REQUIRED", "la sorgente non dichiara il CRS della geometria: fornire --assume-crs (io.inspect propone i candidati)"),
    (DbfEncodingUndecidable, DataMapping, Read, Format, "DBF_ENCODING_REQUIRED", "DBF: codepage sconosciuta o testo non decodificabile esattamente; indicare la codifica con l'opzione encoding (io.inspect propone le candidate) o nel .cpg"),
}

impl Situation {
    #[must_use]
    pub fn error(self) -> PlenoraIoError {
        self.error_with(&PublicMessage::Curated(self.rule().message))
    }

    #[must_use]
    pub fn error_with(self, message: &PublicMessage) -> PlenoraIoError {
        let rule = self.rule();
        PlenoraIoError::redatto(
            rule.code,
            rule.category,
            rule.phase,
            RemoteEffect::None,
            RetryDisposition::Never,
            message,
        )
    }
}

#[cfg(test)]
mod tests;

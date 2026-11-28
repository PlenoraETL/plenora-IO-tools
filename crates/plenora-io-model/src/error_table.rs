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
    (constructors { $(($fs:ident, $fc:ident, $fp:ident, $fi:ident, $fw:literal, $fm:expr)),+ $(,)? }
     scenarios { $(($s:ident, $c:ident, $p:ident, $i:ident, $w:literal, $m:expr)),+ $(,)? }) => {
        rules!(@all $(($fs, $fc, $fp, $fi, $fw, $fm)),+, $(($s, $c, $p, $i, $w, $m)),+);
        /// Situazioni con scenario CLI di conformita, enumerate dal docset.
        pub const ERROR_RULES: &[ErrorRule] = &[$(Situation::$s.rule()),+];
        /// Classificazioni dei costruttori Rust generali, senza scenario CLI univoco.
        pub const CONSTRUCTOR_RULES: &[ErrorRule] = &[$(Situation::$fs.rule()),+];
    };
    (@all $(($s:ident, $c:ident, $p:ident, $i:ident, $w:literal, $m:expr)),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Situation { $($s),+, QuotaExceeded(crate::quota::Quota) }
        impl Situation {
            #[must_use]
            pub const fn rule(self) -> ErrorRule {
                match self { $(Self::$s => ErrorRule {
                    situation: self, category: ErrorCategory::$c,
                    phase: ErrorPhase::$p, code: IoErrorCode::$i, wire_code: $w, message: $m,
                }),+,
                    Self::QuotaExceeded(quota) => ErrorRule { situation: self,
                        message: quota.rule().message, ..Self::ValidationLimit.rule() },
                }
            }
        }
    };
}

rules! {
    constructors {
        (MultipleNativeGeometryFields, Unsupported, Validate, Unsupported, "UNSUPPORTED", "FileGDB: il layer dichiara piu' campi geometrici, e il componente porta una sola geometria per layer (GEO-012)"),
        (UndeclaredGeometryField, Unsupported, Validate, Unsupported, "UNSUPPORTED", "GeoParquet: la lettura comprende una geometria Arrow non dichiarata in geo.columns"),
        (BindingStartup, InvalidConfiguration, Validate, Generic, "CLI_STARTUP", "avvio non disponibile"),
        (BindingDiagnosticBudgetExhaustedValidate, Internal, Validate, Generic, "DIAGNOSTIC_BUDGET_EXHAUSTED", "errore del binding"),
        (BindingXlsBinaryUnsupportedValidate, Unsupported, Validate, Generic, "XLS_BINARY_UNSUPPORTED", "errore del binding"),
        (BindingLayerSelectionRequiredPrepare, InvalidPlan, Prepare, Generic, "LAYER_SELECTION_REQUIRED", "errore del binding"),
        (BindingRuntimeInvocationInvalidValidate, Protocol, Validate, Generic, "RUNTIME_INVOCATION_INVALID", "errore del binding"),
        (BindingLimitWithDeliveryValidate, InvalidPlan, Validate, Generic, "LIMIT_WITH_DELIVERY", "errore del binding"),
        (BindingRuntimeDeadlineInvalidValidate, Protocol, Validate, Generic, "RUNTIME_DEADLINE_INVALID", "errore del binding"),
        (BindingRuntimeClockInvalidValidate, Internal, Validate, Generic, "RUNTIME_CLOCK_INVALID", "errore del binding"),
        (BindingDeadlineExceededValidate, Timeout, Validate, Generic, "DEADLINE_EXCEEDED", "errore del binding"),
        (BindingCliUsagePrepare, InvalidConfiguration, Prepare, Generic, "CLI_USAGE", "errore del binding"),
        (BindingRuntimeErrorEnvelopeInvalidValidate, Internal, Validate, Generic, "RUNTIME_ERROR_ENVELOPE_INVALID", "errore del binding"),
        (BindingRuntimeIdentityInvalidValidate, Protocol, Validate, Generic, "RUNTIME_IDENTITY_INVALID", "errore del binding"),
        (BindingRuntimeRouteInvalidValidate, Protocol, Validate, Generic, "RUNTIME_ROUTE_INVALID", "errore del binding"),
        (BindingRuntimeCapabilityUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_CAPABILITY_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeBindingVersionUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_BINDING_VERSION_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeOperationUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_OPERATION_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeInputContractUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_INPUT_CONTRACT_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeContentTypeUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_CONTENT_TYPE_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeControlUnsupportedValidate, Unsupported, Validate, Generic, "RUNTIME_CONTROL_UNSUPPORTED", "errore del binding"),
        (BindingRuntimeArtifactNotFoundPrepare, NotFound, Prepare, Generic, "RUNTIME_ARTIFACT_NOT_FOUND", "errore del binding"),
        (BindingRuntimeArtifactUnauthorizedPrepare, Authorization, Prepare, Generic, "RUNTIME_ARTIFACT_UNAUTHORIZED", "errore del binding"),
        (BindingRuntimeDeliveryFailedPrepare, Io, Prepare, Generic, "RUNTIME_DELIVERY_FAILED", "errore del binding"),
        (BindingRuntimeDeliveryFailedCommit, Io, Commit, Generic, "RUNTIME_DELIVERY_FAILED", "errore del binding"),
        (BindingRuntimeDeliveryFailedCleanup, Io, Cleanup, Generic, "RUNTIME_DELIVERY_FAILED", "errore del binding"),
        (UncaughtPanic, Internal, Read, Generic, "PANIC", "errore del binding"),
        (InvalidRowDiagnostics, Internal, Validate, Generic, "INVALID_ROW_DIAGNOSTICS", "errore del binding"),

        (FilesystemFailure, Io, Read, Io, "FORMAT_ERROR", "errore filesystem"),
        (InvalidJson, DataMapping, Read, Json, "FORMAT_ERROR", "documento JSON non valido"),
        (InvalidWkb, DataMapping, Validate, Wkb, "FORMAT_ERROR", "geometria WKB non valida"),
        (ValidationLimit, ResourceLimit, Validate, LimitExceeded, "LIMIT_EXCEEDED", "quota superata"),
        (PublicationLimit, ResourceLimit, Commit, LimitExceeded, "LIMIT_EXCEEDED", "quota superata alla pubblicazione"),
        (ContractViolation, InvalidPlan, Validate, Contract, "CONTRACT", "contratto non valido"),
        (UnsupportedOperation, Unsupported, Validate, Unsupported, "UNSUPPORTED", "operazione non supportata"),
        (InvalidSchema, Schema, Validate, Schema, "CONTRACT", "schema non conforme"),
        (InvalidCrs, Crs, Validate, Crs, "CRS_INVALID", "CRS non conforme"),
        (MissingCapability, Unsupported, Validate, Capability, "UNSUPPORTED", "capacita non disponibile"),
        (UnresolvedCrs, Crs, Validate, CrsUnresolved, "CRS_UNRESOLVED", "CRS dichiarato ma non risolto"),
        (OutputExists, Conflict, Commit, OutputExists, "OUTPUT_EXISTS", "destinazione già esistente"),
        (ReaderBusy, Conflict, Prepare, ReaderBusy, "READER_BUSY", "reader già attivo"),
        (ProjectionUnsupported, Unsupported, Prepare, ProjectionUnsupported, "PROJECTION_UNSUPPORTED", "projection Required non supportata"),
        (Cancelled, Cancelled, Validate, Cancelled, "CANCELLED", "operazione annullata dal chiamante"),
        (DeadlineExceeded, Timeout, Validate, Cancelled, "DEADLINE_EXCEEDED", "operazione interrotta per deadline"),
        (ParquetUnterminatedVarint, DataMapping, Read, Format, "FORMAT_ERROR", "flusso dei livelli Parquet con un varint che non termina"),

    }
    scenarios {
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
}

impl Situation {
    #[must_use]
    pub fn error(self) -> PlenoraIoError {
        self.error_with(&PublicMessage::Curated(self.rule().message))
    }

    #[must_use]
    pub fn error_with(self, message: &PublicMessage) -> PlenoraIoError {
        let rule = self.rule();
        let mut error = PlenoraIoError::redatto(
            rule.code,
            rule.category,
            rule.phase,
            RemoteEffect::None,
            RetryDisposition::Never,
            message,
        );
        error.situazione = Some(self);
        error
    }
}

/// Proiezione sul filo: identità della situazione e fallback per errori costruiti esplicitamente.
/// Le precedenze di categoria valgono anche se il chiamante modifica gli assi pubblici.
#[must_use]
pub fn wire_code(error: &PlenoraIoError) -> &'static str {
    use Situation as S;
    if let Some(situation) = error.situazione {
        let rule = situation.rule();
        if (error.category, error.phase, error.code) == (rule.category, rule.phase, rule.code) {
            return rule.wire_code;
        }
    }
    let situation = match (error.category, error.code) {
        (ErrorCategory::InvalidConfiguration, _) => S::InvalidConfiguration,
        (ErrorCategory::Crs, IoErrorCode::Generic) => S::ContradictedCrs,
        (ErrorCategory::NotFound, IoErrorCode::Io) => S::MissingSource,
        (ErrorCategory::NotFound, _) => S::MissingLayer,
        (ErrorCategory::Cancelled, _) => S::Cancelled,
        (ErrorCategory::Timeout, IoErrorCode::Cancelled) => S::DeadlineExceeded,
        _ => match error.code {
            IoErrorCode::OutputExists => S::OutputExists,
            IoErrorCode::Unsupported | IoErrorCode::Capability => S::UnsupportedOperation,
            IoErrorCode::CrsRequired => S::CrsRequired,
            IoErrorCode::Crs => S::InvalidCrs,
            IoErrorCode::Contract | IoErrorCode::Schema => S::ContractViolation,
            IoErrorCode::LimitExceeded => S::ValidationLimit,
            IoErrorCode::ReaderBusy => S::ReaderBusy,
            IoErrorCode::ProjectionUnsupported => S::ProjectionUnsupported,
            IoErrorCode::CrsUnresolved => S::UnresolvedCrs,
            _ => S::InvalidContent,
        },
    };
    situation.rule().wire_code
}

#[cfg(test)]
mod tests;

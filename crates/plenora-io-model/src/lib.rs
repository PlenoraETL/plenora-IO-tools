//! Modello locale di plenora-IO-tools: Arrow, convenzione geometria
//! GeoArrow-WKB, CRS, codec/validazione WKB, limiti, errori e `DataContract`.
//! Non è il futuro crate trasversale `plenora-contracts`.
#![forbid(unsafe_code)]

pub use arrow_array;
pub use arrow_schema;

/// Modello budget unificato del Lotto 0.
///
/// Convive con [`limits`] e [`resource`] fino allo step M4/S7, che rimuove
/// il modello legacy. I tipi **non** sono ri-esportati alla radice: durante
/// la convivenza i due modelli restano nominabili solo dal proprio
/// percorso, cosi' un import dice sempre quale dei due sta usando.
pub mod budget;
pub mod cancellation;
pub mod clock;
pub mod contract;
pub mod crs;
pub mod crs_definizione;
pub mod diagnostics;
pub mod domains;
pub mod error;
pub mod error_table;
pub mod format_options;
pub mod geometry;
pub mod json;
pub mod limits;
#[cfg(feature = "metrics")]
pub mod metrics;
pub mod primary;
pub mod proposte;
pub mod quota;
pub mod vocabolario;
pub mod wkb;
mod wkb_lossless;

pub use cancellation::{CancellationReason, CancellationToken};
pub use clock::PipelineClock;
pub use diagnostics::{
    KnownOrUnknownCount, RowDiagnosticColumn, RowDiagnosticExample, RowDiagnosticKey,
    RowDiagnosticKeyState, RowDiagnosticKeyValue, RowDiagnosticScope, RowDiagnosticWriteOutcome,
    RowDiagnosticWriteState, RowDiagnostics, RowDiagnosticsCompleteness,
    WriteDiagnosticStateCounts, ROW_DIAGNOSTICS_CONTRACT, ROW_DIAGNOSTICS_INDEX_BASIS,
    ROW_DIAGNOSTIC_COLUMN_UNATTESTABLE,
};
pub use error::{
    CapabilityReason, ContractIdentifier, ErrorCategory, ErrorContext, ErrorPhase, IoErrorCode,
    NumeroStrutturale, PlenoraIoError, PublicMessage, RemoteEffect, Result, RetryDisposition,
    MAX_MESSAGE_BYTES,
};

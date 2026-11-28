//! Gestore dei segnali condiviso fra CLI e sonda di processo, che ne verifica anche l’uscita
//! immediata.
//!
//! Le unità sulla decisione vivono in `main.rs` per evitare la doppia enumerazione del
//! harness.

use std::sync::atomic::{AtomicBool, Ordering};

use plenora_io_model::{
    CancellationToken, ErrorCategory, ErrorPhase, IoErrorCode, PlenoraIoError, PublicMessage,
    RemoteEffect, RetryDisposition,
};

/// L'exit code di un'operazione annullata: `128 + SIGINT`, come la shell si
/// aspetta. E' lo stesso che `map_err` assegna alla categoria `Cancelled`, e
/// resta lo stesso quando a uscire e' il secondo segnale invece della pipeline.
pub const EXIT_ANNULLATO: i32 = 130;

/// Rifiuto tipizzato quando non è possibile installare il gestore dei segnali. Mantiene un solo
/// documento JSON su stderr senza anteporre avvisi testuali.
pub const RIFIUTO_SEGNALI: &str =
    "gestore dei segnali non installabile: senza, Ctrl+C terminerebbe il processo senza \
     annullare l'operazione e lo staging resterebbe sul disco";

/// Il primo segnale cancella cooperativamente: ai punti di controllo la pipeline restituisce
/// `CANCELLED` e rilascia staging e spool, senza garanzia temporale sulle chiamate native bloccate.
/// Il secondo termina subito il processo e può lasciare staging; l’installazione fallita
/// restituisce `PlenoraIoError`.
///
/// # Errors
///
/// [`PlenoraIoError`] se il gestore non si installa.
///
/// Vedi [`RIFIUTO_SEGNALI`]
/// per la ragione per cui e' un rifiuto e non un avviso.
pub fn installa_gestore_dei_segnali() -> Result<CancellationToken, PlenoraIoError> {
    let token = CancellationToken::new();
    let armato = token.clone();
    let gia_chiesto = std::sync::Arc::new(AtomicBool::new(false));
    // `ctrlc` non esegue il gestore **dentro** il contesto del segnale: il
    // gestore del sistema si limita a svegliare un thread dedicato, che poi
    // chiama questa chiusura. E' cio' che rende lecito prendere un lock qui —
    // `cancel` ne prende due — dove un gestore vero ammetterebbe solo funzioni
    // async-signal-safe.
    //
    // Nella chiusura resta **una sola** decisione, e non e' una decisione: e'
    // l'uscita. Tutto cio' che si puo' provare senza un segnale sta in
    // [`reagisci_al_segnale`].
    if ctrlc::set_handler(move || {
        if reagisci_al_segnale(&gia_chiesto, &armato) == AzioneDelSegnale::UsciSubito {
            std::process::exit(EXIT_ANNULLATO);
        }
    })
    .is_err()
    {
        return Err(PlenoraIoError::redatto(
            IoErrorCode::Generic,
            ErrorCategory::InvalidConfiguration,
            ErrorPhase::Validate,
            RemoteEffect::None,
            RetryDisposition::Never,
            &PublicMessage::Curated(RIFIUTO_SEGNALI),
        ));
    }
    Ok(token)
}

/// Che cosa fare quando arriva un segnale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AzioneDelSegnale {
    /// Primo segnale: si annulla in modo cooperativo e si lascia rientrare la
    /// pipeline, che liberera' staging e spool scendendo lo stack.
    Annulla,
    /// Segnale successivo: chi lo manda ha gia' chiesto e non aspetta oltre.
    UsciSubito,
}

/// Decide primo e successivi segnali con `swap` atomico prima di `cancel`, affinché una sola
/// chiamata vinca la prima transizione.
///
/// La decisione è provabile in processo; `std::process::exit`
/// è verificata dalla sonda esterna e censita in ASSURANCE-N1.
pub fn reagisci_al_segnale(
    gia_chiesto: &AtomicBool,
    token: &CancellationToken,
) -> AzioneDelSegnale {
    if gia_chiesto.swap(true, Ordering::SeqCst) {
        return AzioneDelSegnale::UsciSubito;
    }
    token.cancel();
    AzioneDelSegnale::Annulla
}

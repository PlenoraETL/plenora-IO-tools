//! Sequenza comune: chiusura nativa, rilettura, misura/pubblicazione, esito.
use crate::descriptor::FinalizationPolicy;
use crate::{publish::PublishOutcome, FidelityAssessment, FormatDescriptor, LossReport, Published};
use plenora_io_model::Result;

/// # Errors
/// Il primo errore di un hook interrompe il ciclo prima della pubblicazione.
pub fn finish<T, S>(
    descriptor: &FormatDescriptor,
    state: T,
    seal: impl FnOnce(T) -> Result<S>,
    verify: impl FnOnce(&mut S) -> Result<LossReport>,
    publish: impl FnOnce(S) -> Result<(u64, PublishOutcome, FidelityAssessment)>,
    take_loss: impl FnOnce(&mut S) -> LossReport,
) -> Result<Published> {
    let mut sealed = seal(state)?;
    let loss = match descriptor.finalization_policy() {
        FinalizationPolicy::Direct => take_loss(&mut sealed),
        FinalizationPolicy::NativeReport => verify(&mut sealed)?,
        FinalizationPolicy::MergeNativeReport => {
            let observed = verify(&mut sealed)?;
            let mut loss = take_loss(&mut sealed);
            loss.merge(&observed);
            loss
        }
    };
    let (bytes, outcome, fidelity) = publish(sealed)?;
    Ok(Published {
        bytes,
        loss,
        fidelity,
        outcome,
    })
}

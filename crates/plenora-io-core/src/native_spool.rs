//! Contabilita' dello spool nativo e celle nullable. I codec delle righe e la
//! scelta memoria/file restano nei driver.
use std::io::{Read, Write};

use plenora_io_model::{
    budget::{OperationBudget, SpillLease},
    ErrorPhase, PlenoraIoError, PublicMessage, Result,
};

pub const NULL: u32 = u32::MAX;

pub struct SpoolBudget {
    bytes: u64,
    limit: u64,
    budget: OperationBudget,
    leases: Vec<SpillLease>,
}

impl SpoolBudget {
    #[must_use]
    pub const fn new(limit: u64, budget: OperationBudget) -> Self {
        Self {
            bytes: 0,
            limit,
            budget,
            leases: Vec::new(),
        }
    }

    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// # Errors
    /// Propaga gli errori di quota, rappresentabilita' e I/O senza cambiare fase.
    pub fn next(&self, length: u64, overflow: impl FnOnce() -> PlenoraIoError) -> Result<u64> {
        let next = self.bytes.checked_add(length).ok_or_else(overflow)?;
        if next > self.limit {
            return Err(plenora_io_model::quota::Quota::InputBytes.exceeded(ErrorPhase::Read));
        }
        Ok(next)
    }

    /// # Errors
    /// Propaga gli errori di quota, rappresentabilita' e I/O senza cambiare fase.
    pub fn reserve(&self, length: u64) -> Result<SpillLease> {
        self.budget.context().lease_spill(length)
    }

    pub fn retain(&mut self, lease: Option<SpillLease>, next: u64) {
        self.leases.extend(lease);
        self.bytes = next;
    }

    /// # Errors
    /// Propaga gli errori di quota, rappresentabilita' e I/O senza cambiare fase.
    pub fn write(
        &mut self,
        output: &mut impl Write,
        bytes: &[u8],
        error: fn(&PublicMessage) -> PlenoraIoError,
        unrepresentable: &'static str,
        overflow: &'static str,
    ) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let length = u64::try_from(bytes.len())
            .map_err(|_| error(&PublicMessage::Curated(unrepresentable)))?;
        let next = self.next(length, || error(&PublicMessage::Curated(overflow)))?;
        let lease = self.reserve(length)?;
        output.write_all(bytes)?;
        self.retain(Some(lease), next);
        Ok(())
    }
}

/// # Errors
/// Propaga gli errori di quota, rappresentabilita' e I/O senza cambiare fase.
pub fn write_value(
    value: Option<&[u8]>,
    length: impl FnOnce(usize) -> Result<u32>,
    mut write: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let length = value.map_or(Ok(NULL), |bytes| length(bytes.len()))?;
    write(&length.to_le_bytes())?;
    if let Some(bytes) = value {
        write(bytes)?;
    }
    Ok(())
}

/// Riusa il buffer del chiamante senza cambiare le allocazioni dei reader.
/// # Errors
/// Propaga gli errori di quota, rappresentabilita' e I/O senza cambiare fase.
pub fn read_value(
    input: &mut impl Read,
    buffer: &mut Vec<u8>,
    truncated: impl Fn() -> PlenoraIoError,
    invalid_length: impl FnOnce() -> PlenoraIoError,
) -> Result<bool> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes).map_err(|_| truncated())?;
    let length = u32::from_le_bytes(bytes);
    if length == NULL {
        return Ok(false);
    }
    let length = usize::try_from(length).map_err(|_| invalid_length())?;
    buffer.resize(length, 0);
    input.read_exact(buffer).map_err(|_| truncated())?;
    Ok(true)
}

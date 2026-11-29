//! Composizione del CRS da evidenze gia' estratte dal driver.
use crate::FormatDescriptor;
use plenora_io_model::{
    crs::{crs_kind_for, CrsKind, ResolvedCrs},
    Result,
};

pub struct NativeCrsEvidence {
    id: Option<String>,
    definition: Option<String>,
    kind: Option<CrsKind>,
}
impl NativeCrsEvidence {
    #[must_use]
    pub const fn new(id: Option<String>, definition: Option<String>) -> Self {
        Self {
            id,
            definition,
            kind: None,
        }
    }
    #[must_use]
    pub const fn known(id: Option<String>, kind: CrsKind, definition: Option<String>) -> Self {
        Self {
            id,
            definition,
            kind: Some(kind),
        }
    }
    /// # Errors
    /// Propaga la stessa verifica di coerenza fra identificatore e definizione del modello.
    pub fn resolve(
        self,
        descriptor: &FormatDescriptor,
        convention_declared: bool,
    ) -> Result<ResolvedCrs> {
        let kind = match self.kind {
            Some(kind) => kind,
            None => crs_kind_for(
                self.id.as_deref(),
                self.definition.as_deref(),
                descriptor.id(),
            )?,
        };
        let resolved = ResolvedCrs::new(self.id, kind, self.definition);
        Ok(if descriptor.stores_east_first(convention_declared) {
            resolved.stored_east_first()
        } else {
            resolved
        })
    }
}

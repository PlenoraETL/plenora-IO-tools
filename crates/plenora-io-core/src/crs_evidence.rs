//! Composizione del CRS dalle evidenze native, con convenzione esplicita.
use plenora_io_model::{
    crs::{crs_kind_for, CrsKind, ResolvedCrs},
    Result,
};

/// # Errors
/// Identificatore e definizione incoerenti.
pub fn resolve(
    id: Option<String>,
    definition: Option<String>,
    kind: Option<CrsKind>,
    driver: &'static str,
    east_first: bool,
) -> Result<ResolvedCrs> {
    let kind = match kind {
        Some(kind) => kind,
        None => crs_kind_for(id.as_deref(), definition.as_deref(), driver)?,
    };
    let resolved = ResolvedCrs::new(id, kind, definition);
    Ok(if east_first {
        resolved.stored_east_first()
    } else {
        resolved
    })
}

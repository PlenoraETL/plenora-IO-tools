//! Regola WKT condivisa da Shapefile e DXF.
use plenora_io_model::crs::CrsDefinitionFormat;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CrsOutput<'a> {
    Verbatim(&'a str),
    Synthesize,
    Unknown,
    Unrepresentable,
}
#[must_use]
pub fn plan_wkt<'a>(
    id: Option<&str>,
    definition: Option<&'a str>,
    grammar: Option<CrsDefinitionFormat>,
    empty_verbatim: bool,
    grammars: &[CrsDefinitionFormat],
    synthesized_ids: &[&str],
) -> CrsOutput<'a> {
    use CrsOutput::{Synthesize, Unknown, Unrepresentable, Verbatim};
    if let Some(text) = definition.filter(|text| empty_verbatim || !text.trim().is_empty()) {
        if grammar.is_some_and(|g| grammars.contains(&g)) {
            return Verbatim(text);
        }
    }
    if id.is_some_and(|id| synthesized_ids.contains(&id)) {
        Synthesize
    } else if definition.is_none() && empty_verbatim {
        Unknown
    } else {
        Unrepresentable
    }
}

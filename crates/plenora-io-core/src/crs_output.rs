//! Scelta della rappresentazione CRS; la validazione delle grammatiche resta nativa.
use crate::FormatDescriptor;
use plenora_io_model::crs::CrsDefinitionFormat;

#[derive(Clone, Copy)]
pub enum CrsOutputPolicy {
    Wkt { empty_verbatim: bool },
    Wkt1,
    ProjJson,
    Native,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CrsOutput<'a> {
    Verbatim(&'a str),
    Synthesize,
    Omit,
    Unknown,
    Identifier(&'a str),
    Unrepresentable,
}

#[must_use]
pub fn plan<'a>(
    descriptor: &FormatDescriptor,
    id: Option<&'a str>,
    definition: Option<&'a str>,
    grammar: Option<CrsDefinitionFormat>,
    valid_projjson: bool,
) -> CrsOutput<'a> {
    use CrsOutput::{Identifier, Omit, Synthesize, Unknown, Unrepresentable, Verbatim};
    match descriptor.crs_output_policy() {
        CrsOutputPolicy::Wkt { empty_verbatim } => {
            if let Some(text) = definition.filter(|text| empty_verbatim || !text.trim().is_empty())
            {
                if grammar.is_some_and(|g| descriptor.crs_verbatim_grammars().contains(&g)) {
                    return Verbatim(text);
                }
            }
            if id.is_some_and(|id| descriptor.crs_synthesized_ids().contains(&id)) {
                Synthesize
            } else if definition.is_none() && empty_verbatim {
                Unknown
            } else {
                Unrepresentable
            }
        }
        CrsOutputPolicy::Wkt1 => definition
            .filter(|_| grammar == Some(CrsDefinitionFormat::Wkt))
            .map_or(Unknown, Verbatim),
        CrsOutputPolicy::Native => definition
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| id.map_or(Unknown, Identifier), Verbatim),
        CrsOutputPolicy::ProjJson => {
            if valid_projjson {
                if let Some(text) = definition {
                    return Verbatim(text);
                }
            }
            if id.is_some_and(|id| descriptor.crs_omitted_ids().contains(&id)) {
                Omit
            } else if id.is_none() && definition.is_none() {
                Unknown
            } else {
                Unrepresentable
            }
        }
    }
}

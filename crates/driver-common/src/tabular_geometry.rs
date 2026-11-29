//! Selezione geometrica tabellare; coordinate native e diagnostica di formato
//! restano negli adattatori, senza parser nel selettore.
use std::collections::BTreeMap;

use plenora_io_model::{error_table::Situation, PublicMessage, Result};

use crate::{colonna_per_nome, ColonnaPerNome};

pub enum TabularGeometry<I> {
    None,
    Wkt(I),
    Xy(I, I),
}

/// La conversione dell'indice avviene subito dopo ciascuna ricerca: anche la
/// precedenza fra overflow nativo e colonna successiva assente resta stabile.
/// # Errors
/// Rifiuta dichiarazioni incompatibili, nomi assenti/ambigui e indici non rappresentabili.
pub fn select<I>(
    headers: &[String],
    options: &BTreeMap<String, String>,
    conflict: &'static str,
    convert: impl Fn(usize) -> Result<I>,
) -> Result<TabularGeometry<I>> {
    let index = |name: &str, missing: &'static str, ambiguous: &'static str| match colonna_per_nome(
        headers, name,
    ) {
        ColonnaPerNome::Unica(offset) => convert(offset),
        ColonnaPerNome::Assente => {
            Err(Situation::MissingOptionColumn.error_with(&PublicMessage::Curated(missing)))
        }
        ColonnaPerNome::Ambigua => {
            Err(Situation::InvalidConfiguration.error_with(&PublicMessage::Curated(ambiguous)))
        }
    };
    if options.contains_key("wkt_column")
        && (options.contains_key("x_column") || options.contains_key("y_column"))
    {
        return Err(Situation::InvalidConfiguration.error_with(&PublicMessage::Curated(conflict)));
    }
    if let Some(name) = options.get("wkt_column") {
        return Ok(TabularGeometry::Wkt(index(
            name,
            "colonna WKT assente dall'intestazione",
            "colonna WKT ambigua: il nome compare piu' volte nell'intestazione",
        )?));
    }
    if let (Some(x), Some(y)) = (options.get("x_column"), options.get("y_column")) {
        return Ok(TabularGeometry::Xy(
            index(
                x,
                "colonna X assente dall'intestazione",
                "colonna X ambigua: il nome compare piu' volte nell'intestazione",
            )?,
            index(
                y,
                "colonna Y assente dall'intestazione",
                "colonna Y ambigua: il nome compare piu' volte nell'intestazione",
            )?,
        ));
    }
    if !options.contains_key("x_column") && !options.contains_key("y_column") {
        return Ok(TabularGeometry::None);
    }
    Err(
        Situation::InvalidConfiguration.error_with(&PublicMessage::Curated(
            "specificare entrambe le opzioni x_column e y_column",
        )),
    )
}

//! Accesso alle opzioni dopo la validazione obbligatoria del piano/input.
use std::{collections::BTreeMap, str::FromStr};

use plenora_io_model::{format_options::SchemaOpzioniFormato, Result};

use crate::FormatDescriptor;

pub struct FormatOptions<'a> {
    values: &'a BTreeMap<String, String>,
    schema: SchemaOpzioniFormato,
}

impl<'a> FormatOptions<'a> {
    #[must_use]
    pub const fn new(descriptor: &FormatDescriptor, values: &'a BTreeMap<String, String>) -> Self {
        Self {
            values,
            schema: descriptor.format_options(),
        }
    }

    /// Solo il valore dichiarato: i default contestuali restano al chiamante.
    #[must_use]
    pub fn explicit(&self, key: &str) -> Option<&'a str> {
        self.values.get(key).map(String::as_str)
    }

    #[must_use]
    pub fn text(&self, key: &str) -> Option<&'a str> {
        self.explicit(key).or_else(|| self.schema.predefinito(key))
    }

    /// # Errors
    /// Restituisce la diagnostica fornita se il valore manca o non e' rappresentabile.
    pub fn parsed<T: FromStr>(
        &self,
        key: &str,
        error: impl FnOnce() -> plenora_io_model::PlenoraIoError,
    ) -> Result<T> {
        self.text(key)
            .and_then(|value| value.parse().ok())
            .ok_or_else(error)
    }
}

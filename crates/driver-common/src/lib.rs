//! Mattoni condivisi dai driver testuali/tabellari (geojson, csv, …):
//! inferenza tipi per colonna JSON↔Arrow, campo geometria `geoarrow.wkb`,
//! conversione array Arrow → JSON. Nessuna logica di formato qui.
#![forbid(unsafe_code)]

pub mod csv_wire;
pub mod filegdb_names;
pub mod inferred_columns;
pub mod observations;
pub mod prevalida_arrow;
pub mod scalar;
pub mod schema_assembly;
pub mod structure;
pub mod tabular_geometry;
pub mod wkb_visit;
pub mod wkt_lossless;
// L'analisi progressiva del WKT: usata da `wkt_lossless`, non esposta.
// Il confine pubblico resta `parse_wkt_bounded`, che aggiunge il tetto in byte
// e la verifica di esprimibilita'.
mod wkt_progressivo;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use arrow_array::builder::{BooleanBuilder, Float64Builder, Int64Builder, StringBuilder};
use arrow_array::{
    Array, ArrayRef, BinaryArray, BooleanArray, Date32Array, Date64Array, Float64Array, Int64Array,
    RecordBatch, StringArray, Time32MillisecondArray, Time32SecondArray, Time64MicrosecondArray,
    Time64NanosecondArray, TimestampMicrosecondArray, TimestampMillisecondArray,
    TimestampNanosecondArray, TimestampSecondArray,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef, TimeUnit};
use serde_json::{Number, Value as JsonValue};

use plenora_io_model::geometry::{
    is_geometry_field, ARROW_EXTENSION_NAME_KEY, GEOARROW_WKB_EXTENSION, GEO_CRS_KEY,
};
use plenora_io_model::PublicMessage;
use plenora_io_model::{PlenoraIoError, Result};

/// CRS di default per i formati WGS84 per specifica (`GeoJSON`, KML).
pub const OGC_CRS84: &str = "OGC:CRS84";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColType {
    Integer,
    Number,
    Boolean,
    Text,
}

impl ColType {
    /// Nome statico del tipo inferito, per i messaggi pubblici.
    ///
    /// Prende il posto di un `{:?}`: `Debug` non e' un formato che qualcuno
    /// abbia promesso di tenere stabile, e stamparlo in un errore pubblico
    /// impegna a non rinominare mai la variante senza averlo mai scritto.
    #[must_use]
    pub const fn nome(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Text => "text",
        }
    }

    #[must_use]
    pub const fn arrow_data_type(self) -> DataType {
        match self {
            Self::Integer => DataType::Int64,
            Self::Number => DataType::Float64,
            Self::Boolean => DataType::Boolean,
            Self::Text => DataType::Utf8,
        }
    }
}

/// Classe osservata durante l'inferenza incrementale di una colonna.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ObservedValueClass {
    Null,
    Integer,
    /// Intero rappresentabile da `i64`, ma non esattamente da `f64`.
    ///
    /// Rimane `Int64` finché la colonna contiene soltanto interi; se compare
    /// anche un numero frazionario la colonna viene promossa a testo, evitando
    /// una conversione silenziosamente lossy.
    WideInteger,
    Number,
    Boolean,
    Text,
}

const MAX_EXACT_F64_INTEGER: i64 = 1_i64 << 53;

#[must_use]
pub const fn classify_i64(value: i64) -> ObservedValueClass {
    if value >= -MAX_EXACT_F64_INTEGER && value <= MAX_EXACT_F64_INTEGER {
        ObservedValueClass::Integer
    } else {
        ObservedValueClass::WideInteger
    }
}

pub fn classify_u64(value: u64) -> ObservedValueClass {
    i64::try_from(value).map_or(ObservedValueClass::Text, classify_i64)
}

/// Stato comune dell'inferenza. La promozione è monotona: una colonna non può
/// tornare a un tipo più ristretto dopo avere osservato un valore incompatibile.
#[derive(Clone, Copy, Debug)]
// I flag sono lo stato dell'automa di promozione, non opzioni di
// configurazione: raggrupparli in un enum cambierebbe la logica monotona.
#[allow(clippy::struct_excessive_bools)]
pub struct TypeAccumulator {
    any: bool,
    all_int: bool,
    all_num: bool,
    all_bool: bool,
    has_fractional_number: bool,
    has_wide_integer: bool,
}

impl Default for TypeAccumulator {
    fn default() -> Self {
        Self {
            any: false,
            all_int: true,
            all_num: true,
            all_bool: true,
            has_fractional_number: false,
            has_wide_integer: false,
        }
    }
}

impl TypeAccumulator {
    pub fn observe(&mut self, class: ObservedValueClass) {
        match class {
            ObservedValueClass::Null => {}
            ObservedValueClass::Integer | ObservedValueClass::WideInteger => {
                self.any = true;
                self.all_bool = false;
                self.has_wide_integer |= class == ObservedValueClass::WideInteger;
            }
            ObservedValueClass::Number => {
                self.any = true;
                self.all_int = false;
                self.all_bool = false;
                self.has_fractional_number = true;
            }
            ObservedValueClass::Boolean => {
                self.any = true;
                self.all_int = false;
                self.all_num = false;
            }
            ObservedValueClass::Text => {
                self.any = true;
                self.all_int = false;
                self.all_num = false;
                self.all_bool = false;
            }
        }
    }

    #[must_use]
    pub const fn column_type(self) -> ColType {
        if !self.any {
            ColType::Text
        } else if self.all_int {
            ColType::Integer
        } else if self.all_bool {
            ColType::Boolean
        } else if self.all_num && !(self.has_fractional_number && self.has_wide_integer) {
            ColType::Number
        } else {
            ColType::Text
        }
    }
}

/// Builder Arrow comune alle colonne inferite dei driver tabellari.
pub struct InferredColumnBuilder {
    inner: InferredColumnBuilderInner,
}

enum InferredColumnBuilderInner {
    Integer(Int64Builder),
    Number(Float64Builder),
    Boolean(BooleanBuilder),
    Text(StringBuilder),
}

impl InferredColumnBuilder {
    #[must_use]
    pub fn new(column_type: ColType) -> Self {
        let inner = match column_type {
            ColType::Integer => InferredColumnBuilderInner::Integer(Int64Builder::new()),
            ColType::Number => InferredColumnBuilderInner::Number(Float64Builder::new()),
            ColType::Boolean => InferredColumnBuilderInner::Boolean(BooleanBuilder::new()),
            ColType::Text => InferredColumnBuilderInner::Text(StringBuilder::new()),
        };
        Self { inner }
    }

    pub fn append_null(&mut self) {
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => builder.append_null(),
            InferredColumnBuilderInner::Number(builder) => builder.append_null(),
            InferredColumnBuilderInner::Boolean(builder) => builder.append_null(),
            InferredColumnBuilderInner::Text(builder) => builder.append_null(),
        }
    }

    fn incompatible_value(column_type: ColType) -> PlenoraIoError {
        PlenoraIoError::schema_redatto(&PublicMessage::CuratedPair(
            "valore non nullo incompatibile con il tipo inferito:",
            column_type.nome(),
        ))
    }

    const fn column_type(&self) -> ColType {
        match self.inner {
            InferredColumnBuilderInner::Integer(_) => ColType::Integer,
            InferredColumnBuilderInner::Number(_) => ColType::Number,
            InferredColumnBuilderInner::Boolean(_) => ColType::Boolean,
            InferredColumnBuilderInner::Text(_) => ColType::Text,
        }
    }

    /// Accoda un valore JSON alla colonna, rispettando il tipo inferito.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se il valore non nullo non è
    /// compatibile con il tipo inferito della colonna o se è un numero non
    /// finito.
    pub fn append_json(&mut self, value: Option<&JsonValue>) -> Result<()> {
        let column_type = self.column_type();
        match value {
            None | Some(JsonValue::Null) => self.append_null(),
            Some(JsonValue::Number(number)) => {
                if let Some(value) = number.as_i64() {
                    return self.append_i64(value);
                }
                if let Some(value) = number.as_u64() {
                    return self.append_u64(value);
                }
                if let Some(value) = number.as_f64() {
                    return self.append_f64(value);
                }
                return Err(Self::incompatible_value(column_type));
            }
            Some(JsonValue::Bool(value)) => return self.append_bool(*value),
            Some(JsonValue::String(value)) => return self.append_str(value),
            Some(other) => match &mut self.inner {
                InferredColumnBuilderInner::Text(builder) => {
                    builder.append_value(other.to_string());
                }
                _ => return Err(Self::incompatible_value(column_type)),
            },
        }
        Ok(())
    }

    /// Accoda un intero con segno alla colonna.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se la colonna è booleana, cioè
    /// incompatibile con un intero.
    pub fn append_i64(&mut self, value: i64) -> Result<()> {
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => builder.append_value(value),
            // La conversione i64 -> f64 e' la semantica voluta della colonna
            // Number; l'inferenza promuove a testo gli interi fuori da 2^53
            // (`WideInteger`), quindi qui non si perde una cifra significativa.
            // Un cast controllato cambierebbe il valore prodotto.
            #[allow(clippy::cast_precision_loss)]
            InferredColumnBuilderInner::Number(builder) => builder.append_value(value as f64),
            InferredColumnBuilderInner::Boolean(_) => {
                return Err(Self::incompatible_value(column_type));
            }
            InferredColumnBuilderInner::Text(builder) => builder.append_value(value.to_string()),
        }
        Ok(())
    }

    /// Accoda un intero senza segno alla colonna.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se il valore eccede `i64` in una
    /// colonna intera o se la colonna è booleana.
    pub fn append_u64(&mut self, value: u64) -> Result<()> {
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => builder.append_value(
                i64::try_from(value).map_err(|_| Self::incompatible_value(column_type))?,
            ),
            // Stessa motivazione di `append_i64`: la conversione u64 -> f64 e'
            // la semantica voluta della colonna Number e l'inferenza esclude
            // gli interi fuori da 2^53.
            #[allow(clippy::cast_precision_loss)]
            InferredColumnBuilderInner::Number(builder) => builder.append_value(value as f64),
            InferredColumnBuilderInner::Boolean(_) => {
                return Err(Self::incompatible_value(column_type));
            }
            InferredColumnBuilderInner::Text(builder) => builder.append_value(value.to_string()),
        }
        Ok(())
    }

    /// Accoda un numero in virgola mobile alla colonna.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se il valore non è finito oppure
    /// se la colonna è intera o booleana.
    pub fn append_f64(&mut self, value: f64) -> Result<()> {
        if !value.is_finite() {
            return Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                "numero non finito non rappresentabile",
            )));
        }
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Number(builder) => builder.append_value(value),
            InferredColumnBuilderInner::Integer(_) | InferredColumnBuilderInner::Boolean(_) => {
                return Err(Self::incompatible_value(column_type));
            }
            InferredColumnBuilderInner::Text(builder) => builder.append_value(value.to_string()),
        }
        Ok(())
    }

    /// Accoda un booleano alla colonna.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se la colonna è numerica.
    pub fn append_bool(&mut self, value: bool) -> Result<()> {
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(_) | InferredColumnBuilderInner::Number(_) => {
                return Err(Self::incompatible_value(column_type));
            }
            InferredColumnBuilderInner::Boolean(builder) => builder.append_value(value),
            InferredColumnBuilderInner::Text(builder) => builder.append_value(value.to_string()),
        }
        Ok(())
    }

    /// Accoda una stringa alla colonna, senza reinterpretarla.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se la colonna non è testuale.
    pub fn append_str(&mut self, value: &str) -> Result<()> {
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(_)
            | InferredColumnBuilderInner::Number(_)
            | InferredColumnBuilderInner::Boolean(_) => {
                return Err(Self::incompatible_value(column_type));
            }
            InferredColumnBuilderInner::Text(builder) => builder.append_value(value),
        }
        Ok(())
    }

    /// Accoda una cella CSV grezza, applicando il parsing del tipo inferito.
    ///
    /// La presenza viene decisa dal chiamante prima del parsing; una colonna
    /// testuale conserva anche stringhe vuote e spazi senza `trim`.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se la cella non è parsabile nel
    /// tipo inferito o se il numero risultante non è finito.
    pub fn append_csv_cell(&mut self, cell: &str) -> Result<()> {
        let trimmed = cell;
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => builder.append_value(
                trimmed
                    .parse::<i64>()
                    .map_err(|_| Self::incompatible_value(column_type))?,
            ),
            InferredColumnBuilderInner::Number(builder) => {
                let value = trimmed
                    .parse::<f64>()
                    .map_err(|_| Self::incompatible_value(column_type))?;
                if !value.is_finite() {
                    return Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                        "numero CSV non finito non rappresentabile",
                    )));
                }
                builder.append_value(value);
            }
            InferredColumnBuilderInner::Boolean(builder) => {
                let value = if trimmed.eq_ignore_ascii_case("true") {
                    true
                } else if trimmed.eq_ignore_ascii_case("false") {
                    false
                } else {
                    return Err(Self::incompatible_value(column_type));
                };
                builder.append_value(value);
            }
            InferredColumnBuilderInner::Text(builder) => builder.append_value(cell),
        }
        Ok(())
    }

    /// Accoda un valore di origine convertendolo con l'estrattore adatto al
    /// tipo inferito della colonna.
    ///
    /// # Errors
    ///
    /// Restituisce [`PlenoraIoError::Schema`] se l'estrattore corrispondente
    /// restituisce `None` o se il numero convertito non è finito.
    pub fn append_converted<'a, T, I, N, B, S>(
        &mut self,
        value: Option<&'a T>,
        integer: I,
        number: N,
        boolean: B,
        text: S,
    ) -> Result<()>
    where
        I: FnOnce(&'a T) -> Option<i64>,
        N: FnOnce(&'a T) -> Option<f64>,
        B: FnOnce(&'a T) -> Option<bool>,
        S: FnOnce(&'a T) -> Option<Cow<'a, str>>,
    {
        let Some(value) = value else {
            self.append_null();
            return Ok(());
        };
        let column_type = self.column_type();
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => {
                builder.append_value(
                    integer(value).ok_or_else(|| Self::incompatible_value(column_type))?,
                );
            }
            InferredColumnBuilderInner::Number(builder) => {
                let converted =
                    number(value).ok_or_else(|| Self::incompatible_value(column_type))?;
                if !converted.is_finite() {
                    return Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
                        "numero non finito non rappresentabile",
                    )));
                }
                builder.append_value(converted);
            }
            InferredColumnBuilderInner::Boolean(builder) => {
                builder.append_value(
                    boolean(value).ok_or_else(|| Self::incompatible_value(column_type))?,
                );
            }
            InferredColumnBuilderInner::Text(builder) => {
                let converted = text(value).ok_or_else(|| Self::incompatible_value(column_type))?;
                builder.append_value(converted.as_ref());
            }
        }
        Ok(())
    }

    pub fn finish(&mut self) -> ArrayRef {
        match &mut self.inner {
            InferredColumnBuilderInner::Integer(builder) => Arc::new(builder.finish()),
            InferredColumnBuilderInner::Number(builder) => Arc::new(builder.finish()),
            InferredColumnBuilderInner::Boolean(builder) => Arc::new(builder.finish()),
            InferredColumnBuilderInner::Text(builder) => Arc::new(builder.finish()),
        }
    }
}

/// Inferisce il tipo di una colonna dai suoi valori JSON non nulli.
pub fn infer_column<'a>(values: impl Iterator<Item = &'a JsonValue>) -> ColType {
    let mut accumulator = TypeAccumulator::default();
    for v in values {
        accumulator.observe(match v {
            JsonValue::Null => ObservedValueClass::Null,
            JsonValue::Number(number) if number.is_i64() => number
                .as_i64()
                .map_or(ObservedValueClass::Text, classify_i64),
            JsonValue::Number(number) if number.is_u64() => number
                .as_u64()
                .map_or(ObservedValueClass::Text, classify_u64),
            JsonValue::Number(_) => ObservedValueClass::Number,
            JsonValue::Bool(_) => ObservedValueClass::Boolean,
            _ => ObservedValueClass::Text,
        });
    }
    accumulator.column_type()
}

/// Costruisce l'array Arrow tipizzato di una colonna proprietà.
#[must_use]
pub fn build_property_array(col: ColType, values: &[Option<JsonValue>]) -> (DataType, ArrayRef) {
    match col {
        ColType::Integer => (
            DataType::Int64,
            Arc::new(Int64Array::from(
                values
                    .iter()
                    .map(|v| v.as_ref().and_then(JsonValue::as_i64))
                    .collect::<Vec<_>>(),
            )),
        ),
        ColType::Number => (
            DataType::Float64,
            Arc::new(Float64Array::from(
                values
                    .iter()
                    .map(|v| v.as_ref().and_then(JsonValue::as_f64))
                    .collect::<Vec<_>>(),
            )),
        ),
        ColType::Boolean => (
            DataType::Boolean,
            Arc::new(BooleanArray::from(
                values
                    .iter()
                    .map(|v| v.as_ref().and_then(JsonValue::as_bool))
                    .collect::<Vec<_>>(),
            )),
        ),
        ColType::Text => (
            DataType::Utf8,
            Arc::new(StringArray::from(
                values
                    .iter()
                    .map(|v| match v {
                        None | Some(JsonValue::Null) => None,
                        Some(JsonValue::String(s)) => Some(s.clone()),
                        Some(other) => Some(other.to_string()),
                    })
                    .collect::<Vec<_>>(),
            )),
        ),
    }
}

/// Campo Arrow per la colonna geometria (`geoarrow.wkb` + `crs`).
#[must_use]
pub fn geometry_field(name: &str, crs_id: &str) -> Field {
    let mut md = HashMap::new();
    md.insert(
        ARROW_EXTENSION_NAME_KEY.to_owned(),
        GEOARROW_WKB_EXTENSION.to_owned(),
    );
    md.insert(GEO_CRS_KEY.to_owned(), crs_id.to_owned());
    Field::new(name, DataType::Binary, true).with_metadata(md)
}

/// Il campo Arrow della geometria, con l'identificatore del CRS quando c'e'.
///
/// Senza CRS il campo porta solo l'estensione `GeoArrow`: una chiave `crs`
/// vuota direbbe un CRS che non esiste, e il contratto della colonna, che
/// `with_geometry_contract_metadata` scrive dopo, dichiara `missing`.
#[must_use]
pub fn geometry_field_opzionale(name: &str, crs_id: Option<&str>) -> Field {
    crs_id.map_or_else(
        || {
            Field::new(name, DataType::Binary, true).with_metadata(HashMap::from([(
                ARROW_EXTENSION_NAME_KEY.to_owned(),
                GEOARROW_WKB_EXTENSION.to_owned(),
            )]))
        },
        |id| geometry_field(name, id),
    )
}

/// Esito della ricerca di una colonna per nome in un'intestazione.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColonnaPerNome {
    /// Nessuna colonna ha quel nome.
    Assente,
    /// Una e una sola colonna ha quel nome: il suo indice.
    Unica(usize),
    /// Piu' colonne hanno quel nome. Scegliere la prima sarebbe una scelta
    /// fatta al posto di chi legge, e la geometria potrebbe uscire dalla
    /// colonna sbagliata senza alcun segnale: il chiamante rifiuta.
    Ambigua,
}

/// Cerca `nome` in `intestazione` per uguaglianza esatta, distinguendo il
/// nome assente da quello ripetuto.
///
/// Un'intestazione CSV o XLSX puo' ripetere un nome; `position` restituiva la
/// prima occorrenza e la richiesta veniva soddisfatta da una colonna scelta in
/// silenzio.
#[must_use]
pub fn colonna_per_nome<S: AsRef<str>>(intestazione: &[S], nome: &str) -> ColonnaPerNome {
    let mut trovate = intestazione
        .iter()
        .enumerate()
        .filter(|(_, candidato)| candidato.as_ref() == nome)
        .map(|(indice, _)| indice);
    match (trovate.next(), trovate.next()) {
        (None, _) => ColonnaPerNome::Assente,
        (Some(indice), None) => ColonnaPerNome::Unica(indice),
        (Some(_), Some(_)) => ColonnaPerNome::Ambigua,
    }
}

/// Indice della prima colonna dichiarata come geometria `GeoArrow` WKB.
/// Celle verificate, schema e colonna geometria (indice e array) se il contratto la porta.
pub type CelleEGeometria<'b> = (
    Vec<ValidatedArray>,
    SchemaRef,
    Option<usize>,
    Option<&'b BinaryArray>,
);
/// Come [`CelleEGeometria`], con la geometria obbligatoria.
pub type CelleConGeometria<'b> = (Vec<ValidatedArray>, SchemaRef, usize, &'b BinaryArray);

/// Le celle verificate di un batch in scrittura, con la colonna geometria se il
/// contratto la porta: la testa di ogni `write` che serializza riga per riga.
/// `formato` e' il tag del driver nel messaggio d'errore.
/// # Errors
/// Celle non valide, o colonna geometria che non e' un `BinaryArray`.
pub fn celle_e_geometria<'b>(
    batch: &'b RecordBatch,
    formato: &'static str,
) -> Result<CelleEGeometria<'b>> {
    let cells = ValidatedArray::columns(batch.columns())?;
    let schema = batch.schema();
    let geom_idx = geometry_index(&schema);
    let geom_col = geom_idx
        .map(|index| {
            batch
                .column(index)
                .as_any()
                .downcast_ref::<BinaryArray>()
                .ok_or_else(|| {
                    PlenoraIoError::formato_redatto(
                        formato,
                        &PublicMessage::Curated("colonna geometria non binaria"),
                    )
                })
        })
        .transpose()?;
    Ok((cells, schema, geom_idx, geom_col))
}

/// Come [`celle_e_geometria`], per i formati che senza geometria non scrivono.
/// # Errors
/// Quelli di [`celle_e_geometria`], piu' l'assenza della colonna geometria.
pub fn celle_con_geometria<'b>(
    batch: &'b RecordBatch,
    formato: &'static str,
) -> Result<CelleConGeometria<'b>> {
    let (cells, schema, geom_idx, geom_col) = celle_e_geometria(batch, formato)?;
    match (geom_idx, geom_col) {
        (Some(index), Some(column)) => Ok((cells, schema, index, column)),
        _ => Err(PlenoraIoError::formato_redatto(
            formato,
            &PublicMessage::Curated("nessuna colonna geometria geoarrow.wkb"),
        )),
    }
}

/// Il nome del layer di un dataset a file singolo: lo stem del percorso.
/// Motivo fallback: nome diagnostico stabile quando la sorgente non offre un
/// nome leggibile.
#[must_use]
pub fn nome_del_layer(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        // Motivo fallback: nome diagnostico stabile quando la sorgente non offre un nome UTF-8.
        .unwrap_or("layer")
        .to_owned()
}

#[must_use]
pub fn geometry_index(schema: &Schema) -> Option<usize> {
    schema
        .fields()
        .iter()
        .position(|field| is_geometry_field(field))
}

// --- i temporali, resi come testo -------------------------------------------
//
// # Perche' esistono queste righe
//
// `SCALAR_TYPES` ammette `ArrowTypeClass::Temporal`, e i formati testuali che
// lo dichiarano promettono `TypeCoercionPolicy::ExplicitText`: una
// serializzazione testuale deterministica. Il renderer pero' non sapeva
// scrivere un temporale e rifiutava, quindi la capability prometteva una cosa
// e il codice ne faceva un'altra -- e a scoprirlo era chi convertiva, a meta'
// di una conversione dichiarata possibile.
//
// # Che cosa la rappresentazione promette
//
// Di essere **deterministica** e di non dipendere dalla macchina: nessun fuso
// locale, nessuna localizzazione, nessuna cifra che compare o sparisce col
// valore. La frazione di secondo si scrive sempre con le cifre dell'unita'
// dichiarata dal tipo -- tre per i millisecondi, sei per i microsecondi, nove
// per i nanosecondi, nessuna per i secondi -- cosi' due valori dello stesso
// tipo hanno sempre la stessa forma.
//
// | tipo Arrow | testo |
// |---|---|
// | `Date32`, `Date64` | `AAAA-MM-GG` |
// | `Time32`, `Time64` | `HH:MM:SS[.fff...]` |
// | `Timestamp` senza fuso | `AAAA-MM-GGTHH:MM:SS[.fff...]` |
// | `Timestamp` con fuso | lo stesso, piu' `Z` |
//
// Il `Z` non e' decorativo e non e' una conversione: Arrow conserva un
// timestamp con fuso come istante **UTC**, e il fuso e' metadato di
// presentazione. Scriverlo senza `Z` direbbe «ora locale di chissa' dove»;
// riproiettarlo nel fuso dichiarato sarebbe una trasformazione, e questo
// prodotto non trasforma.
//
// # Che cosa resta fuori, e non per dimenticanza
//
// `Duration` e `Interval` stanno nella stessa classe `Temporal` e **non**
// vengono scritti. Non sono istanti: sono quantita', e la loro forma testuale
// -- una durata ISO 8601, oppure la tripla mesi/giorni/nanosecondi di
// `Interval` -- e' una scelta di rappresentazione a se', che nessuna
// conversione del catalogo chiede oggi. Restano il rifiuto che erano, e il
// rifiuto nomina la classe.

/// La scala dell'unita': quante frazioni entrano in un secondo, e con quante
/// cifre si scrivono.
const fn scala(unita: TimeUnit) -> (i64, usize) {
    match unita {
        TimeUnit::Second => (1, 0),
        TimeUnit::Millisecond => (1_000, 3),
        TimeUnit::Microsecond => (1_000_000, 6),
        TimeUnit::Nanosecond => (1_000_000_000, 9),
    }
}

/// Anno, mese e giorno dai giorni dall'epoca Unix.
///
/// E' `civil_from_days` di Howard Hinnant, calendario proletticamente
/// gregoriano. Scritto qui invece di prendere una libreria di date: sarebbe una
/// dipendenza in piu' nel perimetro spedito, e in `Cargo.lock`, per quindici
/// righe di aritmetica che non hanno versioni.
const fn data_civile(dall_epoca: i64) -> (i64, i64, i64) {
    let spostati = dall_epoca + 719_468;
    let era = if spostati >= 0 {
        spostati
    } else {
        spostati - 146_096
    } / 146_097;
    let dall_era = spostati - era * 146_097;
    let anni_interi = (dall_era - dall_era / 1460 + dall_era / 36_524 - dall_era / 146_096) / 365;
    let anno = anni_interi + era * 400;
    let dall_anno = dall_era - (365 * anni_interi + anni_interi / 4 - anni_interi / 100);
    let indice = (5 * dall_anno + 2) / 153;
    let giorno = dall_anno - (153 * indice + 2) / 5 + 1;
    let mese = if indice < 10 { indice + 3 } else { indice - 9 };
    (if mese <= 2 { anno + 1 } else { anno }, mese, giorno)
}

fn testo_data(dall_epoca: i64) -> String {
    let (anno, mese, giorno) = data_civile(dall_epoca);
    format!("{anno:04}-{mese:02}-{giorno:02}")
}

/// L'orario, dalle frazioni trascorse dalla mezzanotte.
fn testo_orario(frazioni: i64, per_secondo: i64, cifre: usize) -> String {
    let interi = frazioni.div_euclid(per_secondo);
    let resto = frazioni.rem_euclid(per_secondo);
    let (ore, minuti, secondi) = (interi / 3600, (interi / 60) % 60, interi % 60);
    let base = format!("{ore:02}:{minuti:02}:{secondi:02}");
    if cifre == 0 {
        base
    } else {
        format!("{base}.{resto:0cifre$}")
    }
}

/// Un istante, dalle frazioni dall'epoca.
fn testo_istante(valore: i64, per_secondo: i64, cifre: usize, utc: bool) -> String {
    let per_giorno = per_secondo * 86_400;
    let giorni = valore.div_euclid(per_giorno);
    let nel_giorno = valore.rem_euclid(per_giorno);
    let zulu = if utc { "Z" } else { "" };
    format!(
        "{}T{}{zulu}",
        testo_data(giorni),
        testo_orario(nel_giorno, per_secondo, cifre)
    )
}

/// Arrow Date64 impone giorni interi; gli orari devono stare nel giorno.
fn validate_temporal_cell(col: &ArrayRef, row: usize) -> Result<()> {
    use arrow_array::{
        Date64Array, Time32MillisecondArray, Time32SecondArray, Time64MicrosecondArray,
        Time64NanosecondArray,
    };
    let a = col.as_any();
    let valid = a
        .downcast_ref::<Date64Array>()
        .is_none_or(|a| a.value(row) % 86_400_000 == 0)
        && a.downcast_ref::<Time32SecondArray>()
            .is_none_or(|a| (0..86_400).contains(&a.value(row)))
        && a.downcast_ref::<Time32MillisecondArray>()
            .is_none_or(|a| (0..86_400_000).contains(&a.value(row)))
        && a.downcast_ref::<Time64MicrosecondArray>()
            .is_none_or(|a| (0..86_400_000_000).contains(&a.value(row)))
        && a.downcast_ref::<Time64NanosecondArray>()
            .is_none_or(|a| (0..86_400_000_000_000).contains(&a.value(row)));
    if valid {
        Ok(())
    } else {
        Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
            "valore temporale non rappresentabile esattamente",
        )))
    }
}

/// Il testo di una cella temporale, o `None` se il tipo non e' un istante.
fn testo_temporale(array: &ArrayRef, row: usize) -> Result<Option<String>> {
    validate_temporal_cell(array, row)?;
    let a = array.as_any();
    Ok(match array.data_type() {
        DataType::Date32 => a
            .downcast_ref::<Date32Array>()
            .map(|x| testo_data(i64::from(x.value(row)))),
        // `Date64` sono millisecondi, e la specifica Arrow li vuole multipli
        // di un giorno: si scrive la data, non l'istante.
        DataType::Date64 => a
            .downcast_ref::<Date64Array>()
            .map(|x| testo_data(x.value(row).div_euclid(86_400_000))),
        DataType::Time32(unita) => {
            let (per_secondo, cifre) = scala(*unita);
            match unita {
                TimeUnit::Second => a
                    .downcast_ref::<Time32SecondArray>()
                    .map(|x| testo_orario(i64::from(x.value(row)), per_secondo, cifre)),
                TimeUnit::Millisecond => a
                    .downcast_ref::<Time32MillisecondArray>()
                    .map(|x| testo_orario(i64::from(x.value(row)), per_secondo, cifre)),
                // `Time32` porta solo secondi e millisecondi: le altre due
                // unita' non sono costruibili con questo tipo.
                TimeUnit::Microsecond | TimeUnit::Nanosecond => None,
            }
        }
        DataType::Time64(unita) => {
            let (per_secondo, cifre) = scala(*unita);
            match unita {
                TimeUnit::Microsecond => a
                    .downcast_ref::<Time64MicrosecondArray>()
                    .map(|x| testo_orario(x.value(row), per_secondo, cifre)),
                TimeUnit::Nanosecond => a
                    .downcast_ref::<Time64NanosecondArray>()
                    .map(|x| testo_orario(x.value(row), per_secondo, cifre)),
                TimeUnit::Second | TimeUnit::Millisecond => None,
            }
        }
        DataType::Timestamp(unita, fuso) => {
            let (per_secondo, cifre) = scala(*unita);
            let utc = fuso.is_some();
            match unita {
                TimeUnit::Second => a
                    .downcast_ref::<TimestampSecondArray>()
                    .map(|x| testo_istante(x.value(row), per_secondo, cifre, utc)),
                TimeUnit::Millisecond => a
                    .downcast_ref::<TimestampMillisecondArray>()
                    .map(|x| testo_istante(x.value(row), per_secondo, cifre, utc)),
                TimeUnit::Microsecond => a
                    .downcast_ref::<TimestampMicrosecondArray>()
                    .map(|x| testo_istante(x.value(row), per_secondo, cifre, utc)),
                TimeUnit::Nanosecond => a
                    .downcast_ref::<TimestampNanosecondArray>()
                    .map(|x| testo_istante(x.value(row), per_secondo, cifre, utc)),
            }
        }
        _ => None,
    })
}

/// Valore JSON di una cella Arrow (per la scrittura verso formati testuali).
///
/// # Errors
///
/// Restituisce [`PlenoraIoError::Schema`] per un `Float32`/`Float64` non
/// finito, un Date64 non allineato al giorno o un orario fuori intervallo,
/// e [`PlenoraIoError::Unsupported`] per un tipo Arrow non
/// convertibile in JSON senza perdita.
/// Valida tutto l'array prima della lettura; rifiuta anche indici fuori limite.
/// Nei cicli usare [`ValidatedArray`] per validare una volta sola per array.
pub fn json_from_array(array: &ArrayRef, row: usize) -> Result<JsonValue> {
    ValidatedArray::new(array)?.json(row)
}

/// Snapshot Arrow validato integralmente, riutilizzabile per tutte le righe.
/// Il campo privato impedisce di costruire un renderer senza validazione.
pub struct ValidatedArray(ArrayRef);

impl ValidatedArray {
    /// Prepara i renderer di un batch che il `LimitedWriter` ha gia' validato
    /// (buffer, offset, null bitmap e figli): nessuna seconda scansione.
    /// # Errors
    /// Nessuno oggi; la firma resta fallibile per i renderer futuri.
    pub fn columns(arrays: &[ArrayRef]) -> Result<Vec<Self>> {
        Ok(arrays.iter().map(|array| Self(Arc::clone(array))).collect())
    }

    /// Valida anche le celle successive a quella che verra' letta.
    /// # Errors
    /// Rifiuta buffer, offset, null bitmap e figli non validi.
    pub fn new(array: &ArrayRef) -> Result<Self> {
        let data = array.to_data();
        data.validate_full().map_err(|_| {
            PlenoraIoError::schema_redatto(&PublicMessage::Curated("array Arrow non valido"))
        })?;
        Ok(Self(arrow_array::make_array(data)))
    }

    /// Converte una cella dello snapshot, senza ripetere la scansione.
    /// # Errors
    /// Rifiuta indici fuori limite e valori non rappresentabili.
    pub fn json(&self, row: usize) -> Result<JsonValue> {
        json_validated(&self.0, row)
    }

    /// Testo lossless della cella; null rimane assente.
    /// # Errors
    /// Propaga gli errori di [`Self::json`].
    pub fn text(&self, row: usize) -> Result<Option<String>> {
        Ok(match self.json(row)? {
            JsonValue::Null => None,
            JsonValue::String(value) => Some(value),
            other => Some(other.to_string()),
        })
    }
}

impl ValidatedArray {
    /// # Errors
    /// Rifiuta indici fuori limite; il valore prende in prestito lo snapshot validato.
    pub fn scalar(&self, row: usize) -> Result<scalar::Scalar<'_>> {
        scalar::borrowed(self.0.as_ref(), row)
    }
    #[must_use]
    pub fn data_type(&self) -> &DataType {
        self.0.data_type()
    }

    /// Accesso al tipo concreto dello snapshot gia' validato.
    #[must_use]
    pub fn as_any(&self) -> &dyn std::any::Any {
        self.0.as_any()
    }

    /// Null bitmap dello snapshot gia' validato.
    #[must_use]
    pub fn is_null(&self, row: usize) -> bool {
        self.0.is_null(row)
    }
}

fn json_validated(array: &ArrayRef, row: usize) -> Result<JsonValue> {
    use scalar::Scalar;
    match scalar::borrowed(array.as_ref(), row)? {
        Scalar::Null => return Ok(JsonValue::Null),
        Scalar::Signed(v) => return Ok(JsonValue::from(v)),
        Scalar::Unsigned(v) => return Ok(JsonValue::from(v)),
        Scalar::Float(v) => {
            return Number::from_f64(v).map(JsonValue::Number).ok_or_else(|| {
                plenora_io_model::error_table::Situation::NonFiniteWriteValue.error()
            })
        }
        Scalar::Boolean(v) => return Ok(JsonValue::Bool(v)),
        Scalar::Text(v) => return Ok(JsonValue::String(v.to_owned())),
        Scalar::Binary(_) | Scalar::Other => {}
    }
    if let Some(testo) = testo_temporale(array, row)? {
        return Ok(JsonValue::String(testo));
    }
    // Il `Debug` di `DataType` e' testo di una dipendenza: puo' contenere
    // nomi di campo e metadati letti dal file, e non e' un formato che arrow
    // abbia promesso di tenere stabile. Al suo posto la classe, che e' un
    // vocabolario nostro.
    Err(plenora_io_core::capabilities::unsupported_arrow_type(
        array.data_type(),
    ))
}

/// Conteggio saturante da `usize` a `u64`, per i numeri strutturali.
///
/// Non e' un fallback: su ogni piattaforma che ci interessa `usize` sta in
/// `u64`, e il ramo saturante esiste solo perche' il compilatore non lo sa. La
/// forma esplicita evita che ogni driver migrato aggiunga il proprio
/// `unwrap_or(u64::MAX)` al registro dei fallback, dove somiglierebbe a una
/// decisione presa in mancanza di meglio invece che a una conversione totale.
#[must_use]
pub const fn saturating_u64(value: usize) -> u64 {
    if value as u128 > u64::MAX as u128 {
        u64::MAX
    } else {
        value as u64
    }
}

/// Classe statica di un tipo Arrow, per i messaggi pubblici.
///
/// Nome della famiglia dalla tabella unica del core.
#[must_use]
pub const fn classe_arrow(tipo: &DataType) -> &'static str {
    plenora_io_core::capabilities::arrow_type_class(tipo).nome()
}

/// Rappresentazione testuale lossless di una cella Arrow, con `None` per null.
///
/// # Errors
///
/// Propaga gli errori di [`json_from_array`].
/// Valida tutto l'array prima della lettura; rifiuta anche indici fuori limite.
/// Nei cicli usare [`ValidatedArray`] per validare una volta sola per array.
pub fn cell_string(array: &ArrayRef, row: usize) -> Result<Option<String>> {
    ValidatedArray::new(array)?.text(row)
}

#[cfg(test)]
mod tests;

/// Whether parsing a native decimal and writing its shortest round-trip decimal
/// changes its value. Decimal spelling (zeros, exponent) is not data loss.
#[must_use]
pub fn decimal_value_changes(text: &str) -> bool {
    fn canonical(text: &str) -> Option<(bool, String, i64)> {
        let text = text.trim();
        let negative = text.starts_with('-');
        let text = text.trim_start_matches(['-', '+']);
        let (mantissa, exponent) = text
            .split_once(['e', 'E'])
            .map_or(Some((text, 0)), |(m, e)| {
                e.parse::<i64>().ok().map(|e| (m, e))
            })?;
        let decimals = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
        let mut digits: String = mantissa.chars().filter(|&c| c != '.').collect();
        if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        digits = digits.trim_start_matches('0').to_owned();
        if digits.is_empty() {
            return Some((negative, String::from("0"), 0));
        }
        let trailing = digits.len() - digits.trim_end_matches('0').len();
        digits.truncate(digits.len() - trailing);
        let exponent = exponent
            .checked_sub(i64::try_from(decimals).ok()?)?
            .checked_add(i64::try_from(trailing).ok()?)?;
        Some((negative, digits, exponent))
    }
    let Ok(value) = text.trim().parse::<f64>() else {
        return false;
    };
    if !value.is_finite() {
        return true;
    }
    canonical(text) != canonical(&value.to_string())
}

#[cfg(test)]
mod decimal_comparison_tests;

// --- proposte di colonne geometriche (CSV, XLSX) ---------------------------

/// I nomi che per convenzione portano una geometria WKT, confrontati senza
/// maiuscole. Tabella unica per CSV e XLSX: un nome aggiunto qui vale per
/// entrambi, e nessuno dei due ne ha un elenco proprio da tenere allineato.
const NOMI_WKT: &[&str] = &[
    "wkt",
    "geom",
    "geometry",
    "geometria",
    "the_geom",
    "shape",
    "wkb_geometry",
    "geom_wkt",
];

/// Le coppie (ascissa, ordinata) che per convenzione portano un punto.
const COPPIE_XY: &[(&str, &str)] = &[
    ("x", "y"),
    ("lon", "lat"),
    ("lng", "lat"),
    ("long", "lat"),
    ("longitude", "latitude"),
    ("longitudine", "latitudine"),
    ("easting", "northing"),
    ("east", "north"),
    ("est", "nord"),
    ("x_coord", "y_coord"),
    ("coord_x", "coord_y"),
    ("xcoord", "ycoord"),
    ("pos_x", "pos_y"),
];

/// Il tipo inferito di una colonna, quanto basta a una proposta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClasseColonna {
    Testo,
    Numero,
    Altro,
}

impl ClasseColonna {
    /// La classe di un tipo Arrow inferito dai driver tabellari.
    #[must_use]
    pub const fn di(tipo: &DataType) -> Self {
        match tipo {
            DataType::Utf8 | DataType::LargeUtf8 => Self::Testo,
            DataType::Int8
            | DataType::Int16
            | DataType::Int32
            | DataType::Int64
            | DataType::UInt8
            | DataType::UInt16
            | DataType::UInt32
            | DataType::UInt64
            | DataType::Float16
            | DataType::Float32
            | DataType::Float64
            | DataType::Decimal128(_, _)
            | DataType::Decimal256(_, _) => Self::Numero,
            _ => Self::Altro,
        }
    }
}

/// Le opzioni di formato che dichiarerebbero una geometria in una sorgente
/// tabellare che non ne dichiara, dal nome e dal tipo inferito delle colonne.
///
/// Regola unica, per enumerazione delle tabelle sopra: una colonna di testo il
/// cui nome e' in [`NOMI_WKT`] propone `wkt_column`; una coppia di colonne
/// numeriche i cui nomi sono una riga di [`COPPIE_XY`] propone
/// `x_column`/`y_column`. Un nome che l'intestazione ripete non si propone:
/// l'opzione che ne nascerebbe sarebbe rifiutata come ambigua. I valori non
/// sono interpretati, e la ragione lo dichiara.
///
/// `colonne` sono tutte le colonne del layer con il loro tipo inferito, nel
/// loro ordine; le proposte escono nell'ordine delle tabelle, poi delle
/// colonne, cosi' due sorgenti uguali danno la stessa lista.
#[must_use]
pub fn proposte_geometria(
    colonne: &[(&str, ClasseColonna)],
) -> Vec<plenora_io_model::proposte::PropostaGeometria> {
    use plenora_io_model::proposte::{PropostaGeometria, RagioneGeometria};
    let intestazione: Vec<&str> = colonne.iter().map(|(nome, _)| *nome).collect();
    // Una colonna per nome minuscolo, solo se unica nell'intestazione per
    // quel nome esatto: e' la stessa condizione che `colonna_per_nome` impone
    // all'opzione che ne nascerebbe.
    let unica = |minuscolo: &str, classe: ClasseColonna| -> Option<&str> {
        let mut trovate = colonne
            .iter()
            .filter(|(nome, _)| nome.to_ascii_lowercase() == minuscolo);
        let (nome, classe_trovata) = trovate.next()?;
        if trovate.next().is_some() || *classe_trovata != classe {
            return None;
        }
        matches!(
            colonna_per_nome(&intestazione, nome),
            ColonnaPerNome::Unica(_)
        )
        .then_some(*nome)
    };
    let mut proposte = Vec::new();
    for nome in NOMI_WKT {
        if let Some(colonna) = unica(nome, ClasseColonna::Testo) {
            proposte.push(PropostaGeometria {
                options: std::collections::BTreeMap::from([(
                    "wkt_column".to_owned(),
                    colonna.to_owned(),
                )]),
                reason: RagioneGeometria::NameAndType,
            });
        }
    }
    for (x, y) in COPPIE_XY {
        if let (Some(cx), Some(cy)) = (
            unica(x, ClasseColonna::Numero),
            unica(y, ClasseColonna::Numero),
        ) {
            proposte.push(PropostaGeometria {
                options: std::collections::BTreeMap::from([
                    ("x_column".to_owned(), cx.to_owned()),
                    ("y_column".to_owned(), cy.to_owned()),
                ]),
                reason: RagioneGeometria::NameAndType,
            });
        }
    }
    proposte
}

/// Completa un batch con geometria opzionale e attributi inferiti.
/// # Errors
/// Schema o cardinalità incompatibili con gli array costruiti.
pub fn finish_geometry_batch(
    error: fn(&PublicMessage) -> PlenoraIoError,
    schema: &arrow_schema::SchemaRef,
    geom: &mut Option<arrow_array::builder::BinaryBuilder>,
    builders: &mut dyn ExactSizeIterator<Item = ArrayRef>,
    row_count: usize,
) -> Result<arrow_array::RecordBatch> {
    let mut arrays: Vec<ArrayRef> =
        Vec::with_capacity(usize::from(geom.is_some()) + builders.len());
    if let Some(builder) = geom {
        arrays.push(Arc::new(builder.finish()));
    }
    arrays.extend(builders);
    schema_assembly::batch(
        schema.clone(),
        arrays,
        Some(row_count),
        error,
        "costruzione del RecordBatch fallita",
    )
}

#[cfg(test)]
mod proposte_tests;

#[cfg(test)]
mod wkb_visit_tests;

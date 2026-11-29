//! Assemblaggio del contratto e dei batch, senza mapping o parser nativi.
use arrow_array::{ArrayRef, RecordBatch, RecordBatchOptions};
use arrow_schema::SchemaRef;
use plenora_io_model::{
    contract::{DataContract, GeometryColumnContract},
    geometry, PlenoraIoError, PublicMessage, Result,
};

#[must_use]
pub fn contract(
    schema: SchemaRef,
    geometry_contract: Option<GeometryColumnContract>,
) -> DataContract {
    let schema = match geometry_contract.as_ref() {
        Some(g) => geometry::schema_from_native_fields(&schema, g),
        None => schema,
    };
    DataContract::new(schema, geometry_contract)
}

/// # Errors
/// Propaga la diagnostica nativa se schema, array o cardinalita' sono incompatibili.
pub fn batch(
    schema: SchemaRef,
    arrays: Vec<ArrayRef>,
    rows: Option<usize>,
    error: fn(&PublicMessage) -> PlenoraIoError,
    message: &'static str,
) -> Result<RecordBatch> {
    RecordBatch::try_new_with_options(
        schema,
        arrays,
        &RecordBatchOptions::new().with_row_count(rows),
    )
    .map_err(|_| error(&PublicMessage::Curated(message)))
}

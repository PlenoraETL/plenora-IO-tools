//! Assemblaggio del contratto e dei batch, senza mapping o parser nativi.
use arrow_array::{ArrayRef, RecordBatch, RecordBatchOptions};
use arrow_schema::{Schema, SchemaRef};
use plenora_io_core::{descriptor::SchemaAssembly, FormatDescriptor};
use plenora_io_model::{
    contract::{DataContract, GeometryColumnContract},
    geometry, PlenoraIoError, PublicMessage, Result,
};
use std::sync::Arc;

#[must_use]
pub fn contract(
    descriptor: &FormatDescriptor,
    schema: SchemaRef,
    geometry_contract: Option<GeometryColumnContract>,
) -> DataContract {
    let schema = match descriptor.schema_assembly() {
        SchemaAssembly::Native => geometry_contract.as_ref().map_or_else(
            || schema.clone(),
            |g| geometry::schema_from_native_fields(&schema, g),
        ),
        SchemaAssembly::FirstGeometry => {
            let fields = schema
                .fields()
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    geometry_contract.as_ref().filter(|_| i == 0).map_or_else(
                        || f.as_ref().clone(),
                        |g| geometry::with_geometry_contract_metadata(f, g),
                    )
                })
                .collect::<Vec<_>>();
            geometry::with_contract_version(Arc::new(Schema::new_with_metadata(
                fields,
                schema.metadata().clone(),
            )))
        }
        SchemaAssembly::Versioned => geometry::with_contract_version(schema),
        SchemaAssembly::Canonical => schema,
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

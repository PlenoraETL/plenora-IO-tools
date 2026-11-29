//! Vista scalare senza allocazioni; codec e vincoli restano del formato.
use arrow_array::{
    Array, BinaryArray, BinaryViewArray, BooleanArray, FixedSizeBinaryArray, Float16Array,
    Float32Array, Float64Array, Int16Array, Int32Array, Int64Array, Int8Array, LargeBinaryArray,
    LargeStringArray, StringArray, StringViewArray, UInt16Array, UInt32Array, UInt64Array,
    UInt8Array,
};
use plenora_io_model::{PlenoraIoError, PublicMessage, Result};

#[derive(Clone, Copy)]
pub enum Scalar<'a> {
    Null,
    Signed(i64),
    Unsigned(u64),
    Float(f64),
    Boolean(bool),
    Text(&'a str),
    Binary(&'a [u8]),
    Other,
}

/// # Errors
/// Rifiuta un indice oltre la cardinalita' dell'array.
pub(super) fn borrowed(array: &dyn Array, row: usize) -> Result<Scalar<'_>> {
    if row >= array.len() {
        return Err(PlenoraIoError::schema_redatto(&PublicMessage::Curated(
            "indice cella Arrow fuori limite",
        )));
    }
    if array.is_null(row) {
        return Ok(Scalar::Null);
    }
    let a = array.as_any();
    macro_rules! value {
        ($ty:ty, $kind:ident, $convert:expr) => {
            if let Some(values) = a.downcast_ref::<$ty>() {
                return Ok(Scalar::$kind(($convert)(values.value(row))));
            }
        };
    }
    value!(Int8Array, Signed, i64::from);
    value!(Int16Array, Signed, i64::from);
    value!(Int32Array, Signed, i64::from);
    value!(Int64Array, Signed, i64::from);
    value!(UInt8Array, Unsigned, u64::from);
    value!(UInt16Array, Unsigned, u64::from);
    value!(UInt32Array, Unsigned, u64::from);
    value!(UInt64Array, Unsigned, u64::from);
    if let Some(values) = a.downcast_ref::<Float16Array>() {
        return Ok(Scalar::Float(values.value(row).to_f64()));
    }
    value!(Float32Array, Float, f64::from);
    value!(Float64Array, Float, f64::from);
    value!(BooleanArray, Boolean, std::convert::identity);
    value!(StringArray, Text, std::convert::identity);
    value!(LargeStringArray, Text, std::convert::identity);
    value!(StringViewArray, Text, std::convert::identity);
    value!(BinaryArray, Binary, std::convert::identity);
    value!(LargeBinaryArray, Binary, std::convert::identity);
    value!(BinaryViewArray, Binary, std::convert::identity);
    value!(FixedSizeBinaryArray, Binary, std::convert::identity);
    Ok(Scalar::Other)
}

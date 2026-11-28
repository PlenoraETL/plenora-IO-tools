//! Handle e footer validato condivisi da inferenza e lettura.
use super::{
    fmt_err, opzioni_arrow_del_footer, valida_schema_arrow_incorporato, ParquetInput,
    ParquetRecordBatchReaderBuilder, PublicMessage, Result,
};
use parquet::arrow::arrow_reader::ArrowReaderMetadata;

pub struct ParquetAperto {
    sorgente: ParquetInput,
    metadata: ArrowReaderMetadata,
}
impl ParquetAperto {
    pub(super) fn new(sorgente: ParquetInput, tetto: u64) -> Result<Self> {
        let footer = valida_schema_arrow_incorporato(sorgente.clone(), sorgente.length(), tetto)?;
        let metadata = plenora_io_core::driver::leggendo_arrow("parquet", || {
            ArrowReaderMetadata::try_new(footer, opzioni_arrow_del_footer(tetto))
                .map_err(|_| fmt_err(&PublicMessage::Curated("Parquet non valido")))
        })?;
        Ok(Self { sorgente, metadata })
    }
    pub(super) fn sorgente(&self) -> ParquetInput {
        self.sorgente.clone()
    }
    pub(super) fn builder(&self) -> ParquetRecordBatchReaderBuilder<ParquetInput> {
        ParquetRecordBatchReaderBuilder::new_with_metadata(
            self.sorgente.clone(),
            self.metadata.clone(),
        )
    }
}

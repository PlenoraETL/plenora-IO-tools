//! Viste ristrette dei limiti dei parser: mai `InputEntries` come quota di righe.
use crate::ReadOptions;
use plenora_io_model::limits::WkbLimits;

#[derive(Clone, Copy)]
pub struct GeometryRows {
    pub row_limit: Option<u64>,
    pub cella_wkt: WkbLimits,
    pub righe: usize,
}
impl GeometryRows {
    #[must_use]
    pub fn from_read_options(opts: &ReadOptions) -> Self {
        Self {
            row_limit: opts.row_limit,
            cella_wkt: opts.wkb_limits(),
            righe: opts.max_rows(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct TableLimits {
    pub layer: u64,
    pub colonne: usize,
    pub righe: usize,
    pub byte_ingresso: u64,
    pub cella_wkt: WkbLimits,
}
impl TableLimits {
    #[must_use]
    pub fn from_read_options(opts: &ReadOptions) -> Self {
        let rows = GeometryRows::from_read_options(opts);
        Self {
            layer: 0,
            colonne: opts.max_columns(),
            righe: rows.righe,
            byte_ingresso: opts.max_input_bytes(),
            cella_wkt: rows.cella_wkt,
        }
    }
}

#[derive(Clone, Copy)]
pub struct EntityLimits {
    pub row_limit: Option<u64>,
    pub colonne: usize,
    pub righe: usize,
    pub vertici: usize,
}
impl EntityLimits {
    /// Profilo esplicito del harness legacy; la produzione usa le `ReadOptions`.
    #[must_use]
    pub const fn predefinite() -> Self {
        use crate::driver::saturating_usize;
        use plenora_io_model::quota::Quota;
        Self {
            row_limit: None,
            colonne: saturating_usize(Quota::Columns.rule().default),
            righe: saturating_usize(Quota::Rows.rule().default),
            vertici: saturating_usize(Quota::Vertices.rule().default),
        }
    }
    #[must_use]
    pub fn from_read_options(opts: &ReadOptions) -> Self {
        let rows = GeometryRows::from_read_options(opts);
        Self {
            row_limit: rows.row_limit,
            colonne: opts.max_columns(),
            righe: rows.righe,
            vertici: opts.max_vertices(),
        }
    }
}

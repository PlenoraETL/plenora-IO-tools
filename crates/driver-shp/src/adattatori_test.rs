use super::*;

pub fn read_dbf_layout(path: &Path, limit: Option<u64>, scelta: Option<&str>) -> Result<DbfLayout> {
    let path = plenora_io_core::dataset_files::companion(path, "dbf")?;
    let mut file =
        File::open(&path).map_err(|_| err(&PublicMessage::Curated("apertura del DBF fallita")))?;
    let mut header = [0; DBF_HEADER_SIZE];
    file.read_exact(&mut header)
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    let encoding = dbf_fidelity::TextEncoding::from_header(&path, &header, scelta);
    read_dbf_layout_aperto(FileAperto::new(file), &header, encoding, limit)
        .map(|(layout, _)| layout)
}

pub fn valida_intestazione_dbf(path: &Path, limit: Option<u64>) -> Result<()> {
    let mut file =
        File::open(path).map_err(|_| err(&PublicMessage::Curated("apertura del DBF fallita")))?;
    let mut header = [0; DBF_HEADER_SIZE];
    file.read_exact(&mut header)
        .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
    valida_intestazione_aperta(FileAperto::new(file), &header, limit).map(|_| ())
}

pub fn valida_struttura_shp(path: &Path, limit: Option<u64>) -> Result<()> {
    let mut shp = File::open(path)?;
    let mut header = [0; SHP_HEADER_SIZE];
    shp.read_exact(&mut header)?;
    let mut dbf_header = [0; DBF_HEADER_SIZE];
    File::open(plenora_io_core::dataset_files::companion(path, "dbf")?)?
        .read_exact(&mut dbf_header)?;
    let shx = match File::open(plenora_io_core::dataset_files::companion(path, "shx")?) {
        Ok(mut file) => {
            let mut header = [0; SHP_HEADER_SIZE];
            file.read_exact(&mut header)?;
            Some((FileAperto::new(file), header))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    valida_struttura_aperta(FileAperto::new(shp), shx, &header, &dbf_header, limit)
}

impl DbfExactIntegerRows {
    pub fn open(path: &Path, layout: &DbfLayout) -> Result<Self> {
        Self::from_file(
            FileAperto::new(File::open(plenora_io_core::dataset_files::companion(
                path, "dbf",
            )?)?),
            layout,
        )
    }
}

pub struct ShpParserInput {
    pub(super) path: PathBuf,
    pub(super) schema: SchemaRef,
    pub(super) cols: Vec<ShpColumn>,
    pub(super) dbf_layout: DbfLayout,
    pub(super) dimensions: CoordinateDimensions,
    pub(super) expected_shape_type: Option<&'static str>,
    pub(super) expected_active_rows: u64,
    pub(super) include_geometry: bool,
    pub(super) batch_sizer: plenora_io_core::AdaptiveBatchSizer,
    pub(super) layer: LayerContract,
    pub(super) loss: LossReport,
    pub(super) row_diagnostics: ShpRowDiagnosticsConfig,
    pub(super) scope: ReadScope,
    pub(super) cancellation: plenora_io_model::CancellationToken,
}

#[cfg(test)]
pub fn spawn_parser(input: ShpParserInput) -> Result<Box<dyn LayerReader>> {
    let ShpParserInput {
        path,
        schema,
        cols,
        dbf_layout,
        dimensions,
        expected_shape_type,
        expected_active_rows,
        include_geometry,
        batch_sizer,
        layer,
        loss,
        row_diagnostics,
        scope,
        cancellation,
    } = input;
    let aperto = Sorgenti::per_prove(&path, None)?.valida(match scope {
        ReadScope::Complete => None,
        ReadScope::AcceptedRows(n) => Some(n),
    })?;
    super::spawn_parser_aperto(ParserAperto {
        aperto,
        schema,
        cols,
        dbf_layout,
        dimensions,
        expected_shape_type,
        expected_active_rows,
        include_geometry,
        batch_sizer,
        layer,
        loss,
        row_diagnostics,
        scope,
        cancellation,
    })
}
pub fn infer_shp_schema(
    path: &Path,
    limit: Option<u64>,
    scelta: Option<&str>,
) -> Result<ShpInference> {
    super::infer_schema_aperto(&Sorgenti::per_prove(path, scelta)?.valida(limit)?, limit)
}
pub fn infer_geometry_info(path: &Path, count: u32, limit: Option<u64>) -> Result<ShpGeometryInfo> {
    let aperto = Sorgenti::per_prove(path, None)?.valida(limit)?;
    {
        if aperto.layout().record_count != count {
            return Err(err(&PublicMessage::Curated(
                "numero di geometrie diverso dal numero di record DBF",
            )));
        }
    }
    super::infer_geometria_aperta(&aperto, limit)
}

pub fn descrittori_concordi(dichiarati: usize, decodificati: usize) -> Result<()> {
    if dichiarati == decodificati {
        return Ok(());
    }
    Err(err(&PublicMessage::CuratedWith(
        "numero di descrittori DBF incoerente con l'header, descrittori decodificati",
        NumeroStrutturale::Conteggio(driver_common::saturating_u64(decodificati)),
    )))
}

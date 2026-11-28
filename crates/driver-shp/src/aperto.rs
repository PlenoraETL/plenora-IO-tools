//! Handle del dataset e unico confine di costruzione dei decoder.
use super::{
    dbf_fidelity, err, leggi_prj, read_dbf_layout_aperto, valida_struttura_aperta, Arc, BufReader,
    DbfExactIntegerRows, DbfLayout, File, Path, PlenoraIoError, PublicMessage, Read, ReadOptions,
    Result, Seek, SeekFrom, ShapeReader, DBF_HEADER_SIZE, SHP_HEADER_SIZE,
};
use std::io;
use std::sync::Mutex;

/// Cursore indipendente su un handle condiviso; non riapre il percorso.
#[derive(Clone)]
pub struct FileAperto {
    file: Arc<Mutex<File>>,
    posizione: u64,
}

impl FileAperto {
    pub(super) fn new(file: File) -> Self {
        Self {
            file: Arc::new(Mutex::new(file)),
            posizione: 0,
        }
    }
    pub(super) fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.file
            .lock()
            .map_err(|_| io::ErrorKind::Other)?
            .metadata()
    }
}
impl Read for FileAperto {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut file = self.file.lock().map_err(|_| io::ErrorKind::Other)?;
        file.seek(SeekFrom::Start(self.posizione))?;
        let n = file.read(buf)?;
        drop(file);
        self.posizione += n as u64;
        Ok(n)
    }
}
impl Seek for FileAperto {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.posizione = match pos {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.posizione.checked_add_signed(n),
            SeekFrom::End(n) => self.metadata()?.len().checked_add_signed(n),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.posizione)
    }
}

#[derive(Clone)]
pub struct Sorgenti {
    shp: FileAperto,
    shx: Option<(FileAperto, [u8; SHP_HEADER_SIZE])>,
    dbf: FileAperto,
    pub(super) header_shp: [u8; SHP_HEADER_SIZE],
    pub(super) header_dbf: [u8; DBF_HEADER_SIZE],
    pub(super) prj: Result<Option<String>>,
    encoding: Result<dbf_fidelity::TextEncoding>,
    dichiarata: Result<dbf_fidelity::TextEncoding>,
}

impl Sorgenti {
    pub(super) fn apri(path: &Path, opts: &ReadOptions) -> Result<Self> {
        use plenora_io_core::dataset_files::{companion, required, resolve_exact};
        opts.ensure_active()?;
        if std::fs::metadata(path)?.len() > opts.max_input_bytes() {
            return Err(plenora_io_model::quota::Quota::InputBytes
                .exceeded(plenora_io_model::ErrorPhase::Read));
        }
        let (shp, header_shp) = Self::header(path)?;
        driver_common::structure::shapefile_header(&header_shp, shp.metadata()?.len())?;
        let shx = resolve_exact(&companion(path, "shx")?)?
            .map(|path| {
                let (file, header) = Self::header(&path)?;
                driver_common::structure::shapefile_header(&header, file.metadata()?.len())?;
                Ok::<_, PlenoraIoError>((file, header))
            })
            .transpose()?;
        let (dbf, header_dbf) = Self::header(&required(&companion(path, "dbf")?)?)?;
        driver_common::structure::shapefile_dbf_header(&header_dbf, dbf.metadata()?.len())?;
        let dichiarata = dbf_fidelity::TextEncoding::from_header(path, &header_dbf, None);
        let encoding = opts.format_options.get("encoding").map_or_else(
            || dichiarata.clone(),
            |scelta| dbf_fidelity::TextEncoding::from_header(path, &header_dbf, Some(scelta)),
        );
        let prj = leggi_prj(&companion(path, "prj")?);
        Ok(Self {
            shp,
            shx,
            dbf,
            header_shp,
            header_dbf,
            prj,
            encoding,
            dichiarata,
        })
    }

    fn header<const N: usize>(path: &Path) -> Result<(FileAperto, [u8; N])> {
        let invalid = || {
            plenora_io_model::error_table::Situation::InvalidContent.error_with(
                &PublicMessage::CuratedPair(
                    "contenuto vuoto o struttura non valida; formato atteso:",
                    "Shapefile",
                ),
            )
        };
        if !std::fs::symlink_metadata(path)?.is_file() {
            return Err(invalid());
        }
        let mut file = apri_file(path)?;
        let mut header = [0; N];
        file.read_exact(&mut header).map_err(|_| invalid())?;
        Ok((FileAperto::new(file), header))
    }

    pub(super) fn candidati(
        &self,
        limit: Option<u64>,
    ) -> Result<Vec<plenora_io_model::proposte::PropostaCodifica>> {
        dbf_fidelity::candidati_codifica(self.dbf.clone(), &self.dichiarata, limit)
    }

    pub(super) fn valida(&self, row_limit: Option<u64>) -> Result<ShapefileAperto> {
        if row_limit.is_none() {
            valida_struttura_aperta(
                self.shp.clone(),
                self.shx.clone(),
                &self.header_shp,
                &self.header_dbf,
                None,
            )?;
        }
        let (layout, physical_limit) = read_dbf_layout_aperto(
            self.dbf.clone(),
            &self.header_dbf,
            self.encoding.clone(),
            row_limit,
        )?;
        if row_limit.is_some() {
            valida_struttura_aperta(
                self.shp.clone(),
                self.shx.clone(),
                &self.header_shp,
                &self.header_dbf,
                physical_limit,
            )?;
        }
        Ok(ShapefileAperto {
            sorgenti: self.clone(),
            layout,
            physical_limit,
            row_limit,
        })
    }
}

/// I decoder sono accessibili soltanto dopo la validazione dei file aperti.
#[derive(Clone)]
pub struct ShapefileAperto {
    sorgenti: Sorgenti,
    row_limit: Option<u64>,
    layout: DbfLayout,
    physical_limit: Option<u64>,
}
impl ShapefileAperto {
    pub(super) fn per_scope(&self, scope: super::ReadScope) -> Result<Self> {
        let richiesto = match scope {
            super::ReadScope::Complete => None,
            super::ReadScope::AcceptedRows(n) => Some(n),
        };
        if self.row_limit.is_none()
            || richiesto.is_some_and(|n| self.row_limit.is_some_and(|validato| n <= validato))
        {
            Ok(self.clone())
        } else {
            self.sorgenti.valida(richiesto)
        }
    }

    pub(super) const fn layout(&self) -> &DbfLayout {
        &self.layout
    }
    pub(super) const fn physical_limit(&self) -> Option<u64> {
        self.physical_limit
    }

    pub(super) fn shapes(&self) -> Result<ShapeReader<BufReader<FileAperto>>> {
        let source = BufReader::new(self.sorgenti.shp.clone());
        let reader = ShapeReader::new(source);
        reader.map_err(|_| {
            err(&PublicMessage::Curated(
                "geometrie o indice Shapefile non leggibili",
            ))
        })
    }
    pub(super) fn records(&self) -> Result<shapefile::dbase::Reader<BufReader<FileAperto>>> {
        shapefile::dbase::ReaderBuilder::new()
            .with_encoding(shapefile::dbase::encoding::UnicodeLossy)
            .with_options(
                shapefile::dbase::ReadingOptions::default()
                    .character_trim(shapefile::dbase::TrimOption::End),
            )
            .build(BufReader::new(self.sorgenti.dbf.clone()))
            .map_err(|_| err(&PublicMessage::Curated("apertura dello schema DBF fallita")))
    }
    pub(super) fn exact_rows(&self) -> Result<DbfExactIntegerRows> {
        DbfExactIntegerRows::from_file(self.sorgenti.dbf.clone(), &self.layout)
    }
}

#[cfg(test)]
impl Sorgenti {
    pub(super) fn per_prove(path: &Path, scelta: Option<&str>) -> Result<Self> {
        use plenora_io_core::dataset_files::companion;
        let mut shp = File::open(path)?;
        let mut header_shp = [0; SHP_HEADER_SIZE];
        shp.read_exact(&mut header_shp)?;
        let mut dbf = File::open(companion(path, "dbf")?)?;
        let mut header_dbf = [0; DBF_HEADER_SIZE];
        dbf.read_exact(&mut header_dbf)
            .map_err(|_| err(&PublicMessage::Curated("header DBF incompleto")))?;
        let shx = match File::open(companion(path, "shx")?) {
            Ok(mut f) => {
                let mut header = [0; SHP_HEADER_SIZE];
                f.read_exact(&mut header)?;
                Some((FileAperto::new(f), header))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            shp: FileAperto::new(shp),
            shx,
            dbf: FileAperto::new(dbf),
            header_shp,
            header_dbf,
            prj: Ok(None),
            encoding: dbf_fidelity::TextEncoding::from_header(path, &header_dbf, scelta),
            dichiarata: dbf_fidelity::TextEncoding::from_header(path, &header_dbf, None),
        })
    }
}

/// Unico punto di apertura dei membri del dataset.
pub fn apri_file(path: &Path) -> io::Result<File> {
    #[cfg(test)]
    APERTURE.lock().unwrap().push(path.to_owned());
    File::open(path)
}

#[cfg(test)]
static APERTURE: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

#[cfg(test)]
mod prove_aperture;

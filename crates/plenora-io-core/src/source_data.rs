//! Un file logico riapribile, su disco o in memoria, con ownership della quota.
use crate::{ReadOptions, Source};
use plenora_io_model::budget::{InternalMemoryLease, SourceEntry};
use plenora_io_model::{PlenoraIoError, PublicMessage, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
pub struct SourceData {
    nome: PathBuf,
    dati: Option<Arc<[u8]>>,
    aperto: Option<Arc<Mutex<std::fs::File>>>,
    _lease: Option<Arc<Mutex<InternalMemoryLease>>>,
}
impl std::ops::Deref for SourceData {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.nome
    }
}
impl From<PathBuf> for SourceData {
    fn from(nome: PathBuf) -> Self {
        Self {
            nome,
            dati: None,
            aperto: None,
            _lease: None,
        }
    }
}
impl From<&Path> for SourceData {
    fn from(nome: &Path) -> Self {
        nome.to_owned().into()
    }
}
impl From<&PathBuf> for SourceData {
    fn from(nome: &PathBuf) -> Self {
        nome.clone().into()
    }
}
impl From<&Self> for SourceData {
    fn from(source: &Self) -> Self {
        source.clone()
    }
}
impl SourceData {
    /// # Errors
    /// Errore I/O sul file fisico.
    pub fn open(&self) -> std::io::Result<SourceReader> {
        if let Some(file) = &self.aperto {
            return Ok(SourceReader::Shared(FileCursor {
                file: file.clone(),
                position: 0,
            }));
        }
        Ok(match &self.dati {
            Some(dati) => SourceReader::Memory(std::io::Cursor::new(Arc::clone(dati))),
            None => SourceReader::File(std::fs::File::open(&self.nome)?),
        })
    }
    /// Conserva un handle fisico; ogni `open` restituisce un cursore indipendente.
    /// # Errors
    /// Errore I/O all'apertura del file.
    pub fn pin(self) -> std::io::Result<Self> {
        self.pin_with(|path| std::fs::File::open(path))
    }
    /// Conserva il file fornito dal punto di apertura del driver.
    /// # Errors
    /// Errore I/O restituito dall'apertura.
    pub fn pin_with(
        mut self,
        open: impl FnOnce(&Path) -> std::io::Result<std::fs::File>,
    ) -> std::io::Result<Self> {
        if self.dati.is_none() && self.aperto.is_none() {
            self.aperto = Some(Arc::new(Mutex::new(open(&self.nome)?)));
        }
        Ok(self)
    }
    /// # Errors
    /// Errore I/O sui metadati fisici.
    pub fn length(&self) -> std::io::Result<u64> {
        if let Some(file) = &self.aperto {
            return file
                .lock()
                .map_err(|_| std::io::ErrorKind::Other)?
                .metadata()
                .map(|m| m.len());
        }
        self.dati.as_ref().map_or_else(
            || std::fs::metadata(&self.nome).map(|m| m.len()),
            |d| Ok(d.len() as u64),
        )
    }
    #[must_use]
    pub const fn in_memory(&self) -> bool {
        self.dati.is_some()
    }
}
/// Cursore indipendente sul file posseduto dalla sorgente.
pub struct FileCursor {
    file: Arc<Mutex<std::fs::File>>,
    position: u64,
}
impl Read for FileCursor {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let mut file = self.file.lock().map_err(|_| std::io::ErrorKind::Other)?;
        file.seek(SeekFrom::Start(self.position))?;
        let n = file.read(bytes)?;
        drop(file);
        self.position += n as u64;
        Ok(n)
    }
}
impl Seek for FileCursor {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        self.position = match position {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self
                .file
                .lock()
                .map_err(|_| std::io::ErrorKind::Other)?
                .metadata()?
                .len()
                .checked_add_signed(n),
        }
        .ok_or(std::io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}
pub enum SourceReader {
    Shared(FileCursor),
    File(std::fs::File),
    Memory(std::io::Cursor<Arc<[u8]>>),
}
impl Read for SourceReader {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Shared(file) => file.read(bytes),
            Self::File(file) => file.read(bytes),
            Self::Memory(data) => data.read(bytes),
        }
    }
}
impl Seek for SourceReader {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::Shared(file) => file.seek(position),
            Self::File(file) => file.seek(position),
            Self::Memory(data) => data.seek(position),
        }
    }
}
impl Source {
    /// Preflight dei driver riapribili. I byte in memoria restano in memoria
    /// (li ha gia' il chiamante); percorsi e voci d'archivio passano dal
    /// preflight su disco, le voci in una vista con quota di spill: nessuna
    /// voce d'archivio si materializza in RAM.
    /// # Errors
    /// Errori di struttura, archivio, quota, cancellazione e I/O.
    pub fn into_data_observed(
        self,
        descriptor: &crate::FormatDescriptor,
        opts: &mut ReadOptions,
        validate: impl Fn(&SourceData, &ReadOptions) -> Result<()>,
    ) -> Result<SourceData> {
        let (nome, dati) = match opts.sorgente_di(self)? {
            crate::Sorgente::Byte { nome, dati } => (nome, dati),
            altra => {
                let path = crate::driver::osserva_sorgente(
                    altra,
                    opts,
                    Some(descriptor.files()),
                    Some(&|path: &Path, opts: &ReadOptions| validate(&path.into(), opts)),
                )?;
                plenora_io_model::format_options::valida_opzioni(
                    descriptor.id(),
                    descriptor.format_options(),
                    &opts.format_options,
                    plenora_io_model::format_options::FaseOpzione::Lettura,
                )?;
                crate::driver::spool::spill_directory()?;
                return Ok(path.into());
            }
        };
        opts.ensure_active()?;
        crate::archivio::valida_nome(&nome)?;
        let length = dati.len() as u64;
        if length > opts.max_input_bytes() {
            return Err(
                plenora_io_model::quota::Quota::InputBytes.exceeded_measured(
                    plenora_io_model::ErrorPhase::Read,
                    length,
                    opts.max_input_bytes(),
                ),
            );
        }
        let lease = opts
            .budget()
            .context()
            .lease_memory_internal(length.max(1))?;
        let permit = opts.take_input_permit().ok_or_else(|| {
            PlenoraIoError::limite_redatto(&PublicMessage::Curated("permit input gia' speso"))
        })?;
        opts.budget()
            .context()
            .note_entry_visited(&SourceEntry::file(nome.as_bytes(), length, None))?;
        opts.budget().context().observe_input(permit)?;
        let prepared = SourceData {
            nome: nome.into(),
            dati: Some(dati),
            aperto: None,
            _lease: Some(Arc::new(Mutex::new(lease))),
        };
        validate(&prepared, opts)?;
        plenora_io_model::format_options::valida_opzioni(
            descriptor.id(),
            descriptor.format_options(),
            &opts.format_options,
            plenora_io_model::format_options::FaseOpzione::Lettura,
        )?;
        Ok(prepared)
    }
}

#[cfg(test)]
mod tests;

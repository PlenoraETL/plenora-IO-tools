//! `GeoPackage` e `RecordBatch` multilayer, con geometria WKB nativa.
//! Lettura a pagine su rowid; scrittura transazionale su file di staging.
#![forbid(unsafe_code)]

use plenora_io_core::crs_evidence;

use std::path::PathBuf;
use std::sync::Arc;

use arrow_array::builder::{BinaryBuilder, Float64Builder, Int64Builder, StringBuilder};
use arrow_array::{Array, ArrayRef, BinaryArray, RecordBatch, RecordBatchOptions};
#[cfg(test)]
use arrow_array::{
    BinaryViewArray, BooleanArray, FixedSizeBinaryArray, Float16Array, Float32Array, Float64Array,
    Int16Array, Int32Array, Int64Array, Int8Array, LargeBinaryArray, LargeStringArray, StringArray,
    StringViewArray, UInt16Array, UInt32Array, UInt64Array, UInt8Array,
};
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::config::DbConfig;
use rusqlite::types::{ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Statement};

use driver_common::geometry_field;
use plenora_io_core::descriptor::FormatDescriptor;
use plenora_io_core::driver::{
    FormatDriver, FormatWriter, LayerReader, OpenDatasetHandle, Published, ReadOptions, Sink,
    Source, WriteOptions,
};
use plenora_io_core::loss::LossReport;
use plenora_io_core::loss_table::{self, NativeDriver, NativeElement, TransportDirection};

use plenora_io_core::publish::StagedFile;
use plenora_io_core::request::{Bbox, ReadRequest};
use plenora_io_core::{with_write_validation, WritePlan};
use plenora_io_model::contract::{
    CoordinateDimensions, DataContract, FieldId, GeometryColumnContract, GeometryType,
    LayerContract, LayerId,
};
use plenora_io_model::crs::{RawCrs, ResolvedCrs};
use plenora_io_model::limits::WkbLimits;
use plenora_io_model::wkb::decode_wkb;

use plenora_io_model::{NumeroStrutturale, PlenoraIoError, PublicMessage, Result};

fn err(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("gpkg", reason)
}

// Firma per valore imposta dall'uso come funzione in `.map_err(sql_err)`:
// prenderla per riferimento costringerebbe a una closure in ogni chiamata.
#[allow(clippy::needless_pass_by_value)]
fn sql_err(e: rusqlite::Error) -> PlenoraIoError {
    err(&PublicMessage::CuratedPair(
        "errore sqlite:",
        classe_sqlite(&e),
    ))
}

/// Apre SQLite in sola lettura, senza companion e con schema non fidato.
#[cfg(test)]
fn apri_in_lettura(path: &std::path::Path) -> Result<Connection> {
    let path = percorso_sqlite(path)?;
    controlla_companion(&path)?;
    let conn = apri_percorso_sqlite(&path)?;
    Ok(conn)
}

fn controlla_companion(path: &std::path::Path) -> Result<()> {
    for member in DESCRIPTOR
        .files()
        .members
        .iter()
        .filter(|member| member.read == plenora_io_core::dataset_files::ReadMember::Forbidden)
    {
        if plenora_io_core::dataset_files::resolve_exact(&member.path(path))?.is_some() {
            return Err(err(&PublicMessage::Curated(
                "companion SQLite WAL/SHM/journal non ammesso",
            )));
        }
    }
    Ok(())
}

fn percorso_sqlite(path: &std::path::Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .map_err(|_| err(&PublicMessage::Curated("percorso SQLite non accessibile")))?;
    #[cfg(windows)]
    {
        let normal = percorso_win32(&canonical)?;
        if normal.canonicalize().ok().as_ref() != Some(&canonical) {
            return Err(err(&PublicMessage::Curated(
                "percorso SQLite Win32 cambia file",
            )));
        }
        Ok(normal)
    }
    #[cfg(not(windows))]
    Ok(canonical)
}

#[cfg(windows)]
fn percorso_win32(canonical: &std::path::Path) -> Result<PathBuf> {
    let text = canonical
        .to_str()
        .ok_or_else(|| err(&PublicMessage::Curated("percorso SQLite non UTF-8")))?;
    let normal = text.strip_prefix(r"\\?\UNC\").map_or_else(
        || {
            text.strip_prefix(r"\\?\")
                .map_or_else(|| text.to_owned(), str::to_owned)
        },
        |unc| format!(r"\\{unc}"),
    );
    if normal.encode_utf16().count() >= 260 {
        return Err(err(&PublicMessage::Curated(
            "percorso SQLite oltre MAX_PATH non supportato",
        )));
    }
    for part in normal.split('\\').skip(1) {
        let stem = part
            .split('.')
            .next()
            // Motivo fallback: Assenza del valore opzionale: usa la rappresentazione vuota del tipo.
            .unwrap_or_default()
            .to_ascii_uppercase();
        if part.ends_with(['.', ' '])
            || part.contains(':')
            || part.chars().any(char::is_control)
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            })
        {
            return Err(err(&PublicMessage::Curated(
                "percorso SQLite Win32 ambiguo o riservato",
            )));
        }
    }
    let path = PathBuf::from(normal);
    // Su Windows absolute chiama GetFullPathNameW senza prefisso esteso.
    let normalized = std::path::absolute(&path).map_err(|_| {
        err(&PublicMessage::Curated(
            "normalizzazione SQLite Win32 fallita",
        ))
    })?;
    if normalized.as_os_str() != path.as_os_str() {
        return Err(err(&PublicMessage::Curated(
            "normalizzazione SQLite Win32 cambia percorso",
        )));
    }
    Ok(path)
}

fn apri_percorso_sqlite(path: &std::path::Path) -> Result<Connection> {
    // Il payload URI decodificato e' esattamente il nome controllato.
    // immutable evita lettura/creazione dei companion, non blocca scrittori.
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut uri = String::from("file:");
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || b"/-._~:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            use std::fmt::Write;
            write!(uri, "%{byte:02X}")
                .map_err(|_| err(&PublicMessage::Curated("URI SQLite non rappresentabile")))?;
        }
    }
    uri.push_str("?immutable=1");
    #[cfg(test)]
    APERTURE.lock().unwrap().push(path.to_owned());
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(sql_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .map_err(sql_err)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
        .map_err(sql_err)?;
    conn.execute_batch("PRAGMA cell_size_check = ON; PRAGMA mmap_size = 0;")
        .map_err(sql_err)?;
    Ok(conn)
}

/// Classe statica redatta di un errore SQLite.
const fn classe_sqlite(errore: &rusqlite::Error) -> &'static str {
    use rusqlite::Error as E;
    match errore {
        E::SqliteFailure(_, _) => "fallimento del motore",
        E::SqliteSingleThreadedMode => "modalita' single-threaded",
        E::FromSqlConversionFailure(_, _, _) => "conversione dal tipo SQL",
        E::IntegralValueOutOfRange(_, _) => "intero fuori intervallo",
        E::Utf8Error(_, _) => "testo non UTF-8",
        E::NulError(_) => "byte nullo in una stringa",
        E::InvalidParameterName(_) => "nome di parametro non valido",
        E::InvalidPath(_) => "percorso non valido",
        E::ExecuteReturnedResults => "execute ha restituito righe",
        E::QueryReturnedNoRows => "nessuna riga",
        E::QueryReturnedMoreThanOneRow => "piu' di una riga",
        E::InvalidColumnIndex(_) => "indice di colonna non valido",
        E::InvalidColumnName(_) => "nome di colonna non valido",
        E::InvalidColumnType(_, _, _) => "tipo di colonna non atteso",
        E::StatementChangedRows(_) => "numero di righe modificate inatteso",
        E::ToSqlConversionFailure(_) => "conversione verso il tipo SQL",
        E::InvalidQuery => "query non valida",
        E::MultipleStatement => "piu' istruzioni in una sola",
        E::InvalidParameterCount(_, _) => "numero di parametri non valido",
        _ => "altro",
    }
}

// Categorie di perdita stabili, leggibili dagli harness di conformità. Stesso
// stile di `driver-shp` (dbf_numeric_integer_precision_unverifiable): SQLite
// non impone il tipo dichiarato dalla colonna, quindi un file legittimo può
// consegnare un REAL dove il contratto dichiara INTEGER. La conversione resta
// quella storica, ma smette di essere silenziosa (`PRODUCT.md § LossReport`).
const SCHEMA_NORMALIZED: &str = "gpkg_schema_normalized";
const DECLARED_TYPE: &str = "gpkg.declared_type";
const PRIMARY_KEY: &str = "gpkg.primary_key";
const INCOMPATIBLE_STORAGE: &str = "gpkg_incompatible_storage_discarded";
const INVALID_UTF8: &str = "gpkg_invalid_utf8_replaced";
const INTEGER_COLUMN_REAL_TRUNCATED: &str = "gpkg_integer_column_real_truncated";
const INTEGER_COLUMN_REAL_SATURATED: &str = "gpkg_integer_column_real_saturated";
const INTEGER_COLUMN_NON_FINITE_DISCARDED: &str = "gpkg_integer_column_non_finite_discarded";
const REAL_COLUMN_INTEGER_PRECISION_UNVERIFIABLE: &str =
    "gpkg_real_column_integer_precision_unverifiable";

/// Primo intero f64 senza precisione unitaria: oltre questa soglia la
/// conversione `i64 -> f64` non è più esatta. Stessa costante di `driver-shp`.
const FIRST_F64_INTEGER_WITHOUT_UNIT_PRECISION: f64 = 9_007_199_254_740_992.0;

/// Limite di saturazione di `f64 as i64`: 2^63, primo valore positivo non
/// rappresentabile. `i64::MIN` vale esattamente -2^63 ed è rappresentabile,
/// quindi la soglia negativa è stretta e quella positiva è inclusiva.
const SATURATION_BOUND: f64 = 9_223_372_036_854_775_808.0;

/// Esito della coercizione dinamica di `SQLite` verso il tipo dichiarato dal
/// contratto. `None` significa che il valore era già rappresentabile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coercion {
    IncompatibleStorage,
    InvalidUtf8,
    /// REAL frazionario o zero negativo in colonna INTEGER: il valore cambia.
    RealTruncated,
    /// REAL fuori dall'intervallo di `i64`: il valore satura ai limiti.
    RealSaturated,
    /// NaN o infinito in colonna INTEGER: scartato come null, mai convertito
    /// in uno zero plausibile e falso.
    NonFiniteDiscarded,
    /// INTEGER oltre 2^53 in colonna REAL: perde la precisione unitaria.
    IntegerPrecisionUnverifiable,
}

impl Coercion {
    const fn category(self) -> &'static str {
        match self {
            Self::IncompatibleStorage => INCOMPATIBLE_STORAGE,
            Self::InvalidUtf8 => INVALID_UTF8,
            Self::RealTruncated => INTEGER_COLUMN_REAL_TRUNCATED,
            Self::RealSaturated => INTEGER_COLUMN_REAL_SATURATED,
            Self::NonFiniteDiscarded => INTEGER_COLUMN_NON_FINITE_DISCARDED,
            Self::IntegerPrecisionUnverifiable => REAL_COLUMN_INTEGER_PRECISION_UNVERIFIABLE,
        }
    }

    const fn detail(self) -> &'static str {
        match self {
            Self::IncompatibleStorage => "classe di storage incompatibile scartata come null",
            Self::InvalidUtf8 => "sequenza UTF-8 invalida sostituita",
            Self::RealTruncated => "REAL troncato verso zero o con segno dello zero perso",
            Self::RealSaturated => "REAL fuori dall'intervallo i64 saturato ai limiti",
            Self::NonFiniteDiscarded => "valore non finito scartato come null",
            Self::IntegerPrecisionUnverifiable => {
                "INTEGER oltre 2^53 senza precisione intera unitaria"
            }
        }
    }
}

use plenora_io_core::registry::descrittori::gpkg::DESCRIPTOR;

pub struct GpkgDriver;

impl FormatDriver for GpkgDriver {
    fn descriptor(&self) -> &FormatDescriptor {
        &DESCRIPTOR
    }

    // Apertura per layer: conserva il rifiuto locale anche della riconciliazione.
    #[allow(clippy::too_many_lines)]
    fn open(&self, source: Source, mut opts: ReadOptions) -> Result<Box<dyn OpenDatasetHandle>> {
        let aperto = std::cell::RefCell::new(None);
        driver_common::structure::preflight_with(
            self.descriptor(),
            source,
            &mut opts,
            |path, _| {
                let sqlite_path = percorso_sqlite(path)?;
                let conn = apri_percorso_sqlite(&sqlite_path)?;
                for query in [
                    "SELECT table_name,data_type,srs_id FROM gpkg_contents LIMIT 0",
                    "SELECT srs_id,definition FROM gpkg_spatial_ref_sys LIMIT 0",
                ] {
                    conn.prepare(query).map_err(|_| {
                        plenora_io_model::error_table::Situation::InvalidContent.error_with(
                            &PublicMessage::Curated("catalogo GeoPackage assente o non valido"),
                        )
                    })?;
                }
                *aperto.borrow_mut() = Some((sqlite_path, conn));
                Ok(())
            },
        )?;
        let (sqlite_path, conn) = aperto
            .into_inner()
            .ok_or_else(|| plenora_io_model::error_table::Situation::InvalidContent.error())?;
        let tables = feature_tables(&conn)?;
        let mut layers = Vec::new();
        let mut metas = Vec::new();
        let mut rifiuti = BTreeMap::new();
        let mut righe = BTreeMap::new();
        for (i, table_meta) in tables.into_iter().enumerate() {
            let layer_id = LayerId(u32::try_from(i).map_err(|_| {
                plenora_io_model::quota::Quota::InputEntries
                    .exceeded(plenora_io_model::ErrorPhase::Read)
            })?);
            let result = (|| -> Result<(LayerContract, LayerRead)> {
                validate_object(&conn, &table_meta)?;
                if table_meta.data_type == "attributes" {
                    let crs = crs_evidence::resolve(None, None, None, DESCRIPTOR.id(), false)?;
                    let schema::ReadSchema {
                        schema,
                        attrs,
                        properties,
                    } = build_schema(&conn, &table_meta.table, "", &crs)?;
                    let contract = driver_common::schema_assembly::contract(
                        plenora_io_model::geometry::with_contract_version(schema),
                        None,
                    );
                    let native_loss = schema::native_layer_loss(
                        &conn,
                        &table_meta.table,
                        u64::from(layer_id.0),
                        properties.is_some(),
                    )?;
                    let meta = LayerRead {
                        native_loss,
                        table: table_meta.table.clone(),
                        geom_col: String::new(),
                        rtree_table: None,
                        schema: contract.schema.clone(),
                        attrs,
                        properties,
                        layer_srs_id: 0,
                    };
                    return Ok((
                        LayerContract {
                            id: layer_id,
                            name: table_meta.table.clone(),
                            contract,
                        },
                        meta,
                    ));
                }
                let mut crs = crs_for(&conn, table_meta.srs_id)?;
                if matches!(table_meta.srs_id, 0 | -1) {
                    if let Some(id) = opts.assume_crs.as_deref() {
                        crs = crs_evidence::resolve(
                            Some(id.to_owned()),
                            None,
                            None,
                            DESCRIPTOR.id(),
                            true,
                        )?;
                    }
                }
                let rtree_table = registered_rtree(&conn, &table_meta.table, &table_meta.geom_col)?;
                let schema::ReadSchema {
                    schema,
                    attrs,
                    properties,
                } = build_schema(&conn, &table_meta.table, &table_meta.geom_col, &crs)?;
                let mut geometry = GeometryColumnContract::wkb_passthrough(
                    FieldId(0),
                    table_meta.geom_col.clone(),
                    crs,
                    schema.field(0).is_nullable(),
                );
                if matches!(table_meta.srs_id, 0 | -1) && opts.assume_crs.is_none() {
                    geometry.crs = plenora_io_model::crs::CrsResolution::Missing;
                }
                geometry.identita_dichiarata = schema
                    .field(0)
                    .metadata()
                    .get(plenora_io_model::geometry::PLENORA_FIELD_ID_KEY)
                    .and_then(|id| id.parse().ok());
                geometry.dimensions = gpkg_dimensions(table_meta.z, table_meta.m);
                geometry.srid = if matches!(table_meta.srs_id, 0 | -1) {
                    None
                } else {
                    i32::try_from(table_meta.srs_id).ok()
                };
                let declared_type = gpkg_geometry_type(&table_meta.geometry_type_name);
                let (observed, strict_error) = tipi_geometrici_osservati(
                    &conn,
                    &table_meta.table,
                    &table_meta.geom_col,
                    opts.max_rows(),
                    &opts.wkb_limits(),
                    declared_type.is_none(),
                )?;
                if let Some(geometry_type) = declared_type {
                    geometry.set_exact_geometry_types(vec![geometry_type]);
                } else if !observed.is_empty() {
                    geometry.set_exact_geometry_types(observed);
                }
                geometry.native_metadata.insert(
                    "gpkg.geometry_type_name".to_owned(),
                    table_meta.geometry_type_name.clone(),
                );
                geometry
                    .native_metadata
                    .insert("gpkg.z".to_owned(), table_meta.z.to_string());
                geometry
                    .native_metadata
                    .insert("gpkg.m".to_owned(), table_meta.m.to_string());
                geometry.native_metadata.insert(
                    "gpkg.rtree_index".to_owned(),
                    rtree_table.is_some().to_string(),
                );
                let contract = driver_common::schema_assembly::contract(schema, Some(geometry));
                #[cfg(test)]
                {
                    plenora_io_model::primary::validate_contract(&contract)?;
                }
                plenora_io_core::property_plan::validate_gpkg_read_schema(&contract.schema)?;
                let runtime_schema = contract.schema.clone();
                let layer = LayerContract {
                    id: layer_id,
                    name: table_meta.table.clone(),
                    contract,
                };
                // `srs_id` di tabella e' i64 in `gpkg_geometry_columns`; l'header
                // per-feature codifica un i32 (finding #7). Se la tabella
                // dichiara un valore fuori range i32 il file e' gia'
                // non-conforme: fallire chiuso qui evita di normalizzarlo
                // silenziosamente prima ancora di leggere una feature.
                let layer_srs_id = i32::try_from(table_meta.srs_id).map_err(|_| {
                    // Lo `srs_id` non esce: e' un valore letto dal file, e chi
                    // legge l'errore ha il file.
                    err(&PublicMessage::Curated(
                        "gpkg_geometry_columns.srs_id fuori dal range i32; GeoPackage non conforme",
                    ))
                })?;
                // Le verifiche native del catalogo mantengono la precedenza.
                if let Some(error) = strict_error {
                    return Err(error);
                }
                let native_loss = schema::native_layer_loss(
                    &conn,
                    &table_meta.table,
                    u64::from(layer_id.0),
                    properties.is_some(),
                )?;
                let meta = LayerRead {
                    native_loss,
                    rtree_table,
                    table: table_meta.table.clone(),
                    geom_col: table_meta.geom_col.clone(),
                    schema: runtime_schema,
                    properties,
                    attrs,
                    layer_srs_id,
                };
                Ok((layer, meta))
            })();
            let (layer, meta) = match result {
                Ok(value) => {
                    // I rifiuti CRS comuni conservano lo schema, ma non una stima.
                    if !value.0.contract.geometries()?.is_empty() {
                        // COUNT(*) usa il conteggio SQLite del B-tree, senza leggere le feature.
                        let table = table_meta.table.replace('"', "\"\"");
                        let rows: i64 = conn
                            .query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |row| {
                                row.get(0)
                            })
                            .map_err(sql_err)?;
                        if let Ok(rows) = u64::try_from(rows) {
                            righe.insert(layer_id.0, rows);
                        }
                    }
                    value
                }
                Err(error)
                    if matches!(
                        error.category,
                        plenora_io_model::ErrorCategory::ResourceLimit
                            | plenora_io_model::ErrorCategory::Cancelled
                            | plenora_io_model::ErrorCategory::Timeout
                    ) =>
                {
                    return Err(error)
                }
                Err(error) => {
                    rifiuti.insert(layer_id.0, error);
                    layer_rifiutato(layer_id, table_meta)
                }
            };
            layers.push(layer);
            metas.push(meta);
        }
        let mut provenance = LossReport::default();
        for (index, meta) in metas.iter().enumerate() {
            if let Some(properties) = &meta.properties {
                provenance.merge(&properties.report(
                    index as u64,
                    plenora_io_core::property_plan::Phase::SourceWrite,
                )?);
            }
        }
        provenance.validate_property_budget()?;
        plenora_io_core::with_read_budget(
            Box::new(GpkgDataset {
                righe,
                sqlite_path,
                conn: Arc::new(std::sync::Mutex::new(conn)),
                layers,
                metas,
                rifiuti,
            }),
            &opts,
            false,
        )
    }

    fn create(
        &self,
        sink: Sink,
        plan: &WritePlan,
        opts: &WriteOptions,
    ) -> Result<Box<dyn FormatWriter>> {
        self.validate_plan(plan, opts)?;
        let planned_options = contract_plan::prepare_write(plan, opts)?;
        let opts = &planned_options;
        let path = self.prepare_sink(sink)?;
        if path.exists() {
            return Err(PlenoraIoError::destinazione_esistente());
        }
        // Il vincolo non e' scritto qui: e' **dichiarato** nel descrittore, e
        // qui lo si applica. La differenza conta perche' `io.catalog` pubblica
        // la dichiarazione, quindi un chiamante puo' sapere del vincolo prima
        // di provarci invece di scoprirlo da un rifiuto.
        //
        // Questo e' uno dei due formati che il suffisso lo pretendono davvero:
        // OGC 12-128r, requisito 2, dice che un GeoPackage **deve** avere
        // estensione `.gpkg`. Gli stessi byte con un altro nome non sono un
        // GeoPackage conforme, e chi li riceve ha ragione a rifiutarli --
        // quindi scriverli sarebbe produrre un artefatto che si sa gia' essere
        // fuori specifica.
        if DESCRIPTOR
            .sink_path()
            .is_some_and(|vincolo| !vincolo.ammette(&path))
        {
            return Err(PlenoraIoError::non_supportato_redatto(
                &PublicMessage::Curated(
                    "la specifica GeoPackage (OGC 12-128r, requisito 2) impone \
                     l'estensione .gpkg alla destinazione",
                ),
            ));
        }
        let mut names = std::collections::BTreeSet::new();
        for (indice_layer, l) in plan.layers.iter().enumerate() {
            // I nomi dei layer non entrano nei messaggi: vengono dal piano,
            // e il piano ce l'ha chi legge l'errore. Il layer si identifica per
            // indice, che e' un numero strutturale.
            if !names.insert(l.name.clone()) {
                return Err(err(&PublicMessage::CuratedWith(
                    "nome layer duplicato al layer",
                    NumeroStrutturale::Indice(driver_common::saturating_u64(indice_layer)),
                )));
            }
        }
        let staging = StagedFile::with_suffix(
            &path,
            ".gpkg",
            opts.durable,
            opts.max_output_bytes(),
            opts.budget().context(),
        )?
        .for_dataset(*DESCRIPTOR.files())?;
        let conn = Connection::open(staging.path()?).map_err(sql_err)?;
        // Bulk-load veloce: la durabilità è garantita dal publish atomico, non
        // dal file temporaneo (un crash a metà non pubblica nulla).
        conn.execute_batch("PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY;")
            .map_err(sql_err)?;
        init_gpkg(&conn)?;
        let mut layers: Vec<ActiveLayer> = Vec::with_capacity(plan.layers.len());
        for (indice_layer, l) in plan.layers.iter().enumerate() {
            let geom_idx = plenora_io_core::capabilities::write_geometry_index(&l.contract)?;
            let srs_id = geom_idx
                .map(|i| layer_crs(l, i).and_then(|crs| register_srs(&conn, &crs)))
                .transpose()?
                // Motivo fallback: una tabella attributes non ha CRS; zero resta solo nello stato interno del writer.
                .unwrap_or(0);
            layers.push(create_feature_table(
                &conn,
                &l.name,
                &l.contract.schema,
                srs_id,
                l.contract.geometry.as_ref(),
                opts.property_plan(indice_layer),
                geom_idx,
            )?);
        }
        if layers.is_empty() {
            return Err(err(&PublicMessage::Curated("WritePlan senza layer")));
        }
        conn.execute_batch("BEGIN").map_err(sql_err)?;
        with_write_validation(
            Box::new(GpkgWriter {
                metadata_check: plenora_io_core::property_plan::NativeMetadataCheck::new(
                    plan, opts,
                ),
                staging,
                conn: Some(conn),
                layers,
                loss: LossReport::default(),
                limiti_wkb: opts.wkb_limits(),
            }),
            self.descriptor(),
            plan,
            opts,
        )
    }
}

// --- lettura (streaming a pagine) -----------------------------------------

struct LayerRead {
    properties: Option<plenora_io_core::property_plan::PropertyPlan>,
    /// Perdita nativa del catalogo (accessori `gpkg_*`, stili) del layer, letta
    /// una volta in apertura sulla stessa connessione.
    native_loss: LossReport,
    table: String,
    geom_col: String,
    rtree_table: Option<String>,
    schema: SchemaRef,
    attrs: Vec<(String, DataType)>,
    /// SRS ID dichiarato dalla tabella, confrontato con l’header di ogni feature per rifiutare
    /// CRS discordanti.
    layer_srs_id: i32,
}

struct GpkgDataset {
    righe: BTreeMap<u32, u64>,
    sqlite_path: PathBuf,
    /// La connessione dell'apertura, riusata da ogni lettore: il file letto e'
    /// quello che inspect ha verificato, non uno riaperto dal percorso.
    /// `Connection` e' `Send` e non `Sync`; il mutex serializza i lettori di
    /// uno stesso dataset, che il motore apre uno alla volta.
    conn: Arc<std::sync::Mutex<Connection>>,
    layers: Vec<LayerContract>,
    metas: Vec<LayerRead>,
    /// Gli oggetti rifiutati per id conservano il posto e non emettono dati.
    rifiuti: BTreeMap<u32, PlenoraIoError>,
}

impl OpenDatasetHandle for GpkgDataset {
    fn layer_state(&self, layer: LayerId) -> plenora_io_core::driver::LayerReadState<'_> {
        plenora_io_core::driver::LayerReadState {
            refusal: self.rifiuti.get(&layer.0),
            proposals: None,
            estimated_rows: self.righe.get(&layer.0).map(|&rows| {
                plenora_io_model::proposte::RigheStimate {
                    rows,
                    source: plenora_io_model::proposte::FonteRighe::Index,
                }
            }),
        }
    }

    fn preserves_unreadable_objects(&self) -> bool {
        true
    }
    fn layers(&self) -> &[LayerContract] {
        &self.layers
    }
    fn fidelity_assessment(&self) -> plenora_io_core::FidelityAssessment {
        use plenora_io_core::loss::FidelityReasonCode;

        // `Conditional` senza motivi direbbe solo che la fedeltà "dipende".
        // `PRODUCT.md § LossReport chiede di elencare cosa la renderebbe approssimante: qui e'`
        // la tipizzazione dinamica di SQLite, che non impone il tipo dichiarato
        // dalla colonna. La valutazione resta preventiva; le occorrenze reali
        // finiscono nel `LossReport` del reader.
        let mut assessment = DESCRIPTOR.fidelity_assessment();
        assessment.add_reason(
            FidelityReasonCode::TypeCoercion,
            "SQLite non impone il tipo dichiarato: un REAL in colonna INTEGER viene troncato o \
             saturato, un valore non finito o uno storage incompatibile viene scartato come null; \
             UTF-8 invalido viene sostituito, con perdita registrata",
        );
        assessment.add_reason(
            FidelityReasonCode::PrecisionChanged,
            "un INTEGER oltre 2^53 in colonna REAL perde la precisione intera unitaria",
        );
        if self.metas.iter().any(|meta| {
            meta.schema
                .metadata()
                .contains_key("gpkg.schema_normalized")
        }) {
            assessment.add_reason(FidelityReasonCode::StructureChanged,
                "parti dello schema SQL non rappresentate nel contratto: ragioni nel report di lettura");
        }
        assessment
    }

    fn read_descriptor(&self) -> Option<&plenora_io_core::FormatDescriptor> {
        Some(&DESCRIPTOR)
    }
    fn open_verified_reader(
        &self,
        request: &ReadRequest,
        verified: &plenora_io_core::driver::VerifiedLayer,
    ) -> Result<Box<dyn LayerReader>> {
        let idx = verified.index();
        let m = &self.metas[idx];
        // La stessa connessione dell'apertura; i companion WAL/SHM/journal
        // restano vietati anche al momento della lettura.
        let sqlite_path = self.sqlite_path.clone();
        controlla_companion(&sqlite_path)?;
        let quote = |name: &str| format!("\"{}\"", name.replace('"', "\"\""));
        let (selected, schema, layer) = project_gpkg_layer(m, verified);
        let attr_cols: Vec<String> = selected
            .attrs
            .iter()
            .map(|(name, _)| format!("t.{}", quote(name)))
            .collect();
        let mut selected_cols =
            Vec::with_capacity(usize::from(selected.geometry) + attr_cols.len());
        if selected.geometry {
            selected_cols.push(format!("t.{}", quote(&m.geom_col)));
        }
        selected_cols.extend(attr_cols);
        let select = if selected_cols.is_empty() {
            "t.rowid".to_owned()
        } else {
            format!("t.rowid, {}", selected_cols.join(", "))
        };
        let spatial_hint = request.spatial_pruning_hint.filter(valid_bbox);
        // Finding #5 della review 2026-08-15: la paginazione keyset con cursore
        // `i64` inizializzato a zero perdeva le feature con `rowid <= 0`.
        // SQLite consente rowid negativi o zero se assegnati esplicitamente
        // dall'INSERT; senza un `Option<i64>` la prima query eseguirebbe
        // `WHERE rowid > 0` e le scarterebbe silenziosamente. Il pattern
        // `(?1 IS NULL OR t.rowid > ?1)` accetta il primo tick con cursore
        // NULL e i successivi con l'ultimo rowid osservato. `ORDER BY
        // t.rowid LIMIT ?2` conserva l'accesso ordinato al b-tree del rowid
        // in entrambi i rami.
        let (sql, spatial_hint) = match (&m.rtree_table, spatial_hint) {
            (Some(rtree), Some(bbox)) => (
                format!(
                    "SELECT {select} FROM {} AS t
                     JOIN {} AS r ON r.id = t.rowid
                     WHERE (?1 IS NULL OR t.rowid > ?1)
                       AND r.maxx >= ?3 AND r.minx <= ?4
                       AND r.maxy >= ?5 AND r.miny <= ?6
                     ORDER BY t.rowid LIMIT ?2",
                    quote(&m.table),
                    quote(rtree),
                ),
                Some(bbox),
            ),
            _ => (
                format!(
                    "SELECT {select} FROM {} AS t
                     WHERE (?1 IS NULL OR t.rowid > ?1) ORDER BY t.rowid LIMIT ?2",
                    quote(&m.table),
                ),
                None,
            ),
        };
        let native_loss = m.native_loss.clone();
        let reader: Box<dyn LayerReader> = Box::new(GpkgReader {
            sqlite_path,
            conn: Arc::clone(&self.conn),
            sql,
            spatial_hint,
            schema: schema.clone(),
            include_geometry: selected.geometry,
            attrs: selected.attrs,
            batch_sizer: request.batch_sizer(schema.as_ref()),
            // Motivo fallback: Satura al massimo rappresentabile per non sottostimare il limite o il costo.
            remaining: request.scope.row_limit().unwrap_or(u64::MAX),
            last_rowid: None,
            layer_srs_id: m.layer_srs_id,
            layer,
            loss: {
                let mut report = schema_read_loss(&m.schema, request.layer.0);
                report.merge(&native_loss);
                if let Some(properties) = &m.properties {
                    report.merge(&properties.report(
                        u64::from(request.layer.0),
                        plenora_io_core::property_plan::Phase::SourceWrite,
                    )?);
                }
                report
            },
            reported: BTreeSet::new(),
        });
        Ok(reader)
    }
}

struct ProjectedGpkgColumns {
    geometry: bool,
    attrs: Vec<(String, DataType)>,
}

fn project_gpkg_layer(
    meta: &LayerRead,
    verified: &plenora_io_core::driver::VerifiedLayer,
) -> (ProjectedGpkgColumns, SchemaRef, LayerContract) {
    let (indices, layer) = verified.projection();
    let runtime_schema = layer.contract.schema.clone();
    let offset = usize::from(!meta.geom_col.is_empty());
    let geometry = offset == 1 && indices.first() == Some(&0);
    let attrs = indices
        .iter()
        .filter_map(|&index| {
            index
                .checked_sub(offset)
                .and_then(|attr_index| meta.attrs.get(attr_index))
                .cloned()
        })
        .collect();
    (
        ProjectedGpkgColumns { geometry, attrs },
        runtime_schema,
        layer,
    )
}

struct GpkgReader {
    remaining: u64,
    sqlite_path: PathBuf,
    conn: Arc<std::sync::Mutex<Connection>>,
    sql: String,
    spatial_hint: Option<Bbox>,
    schema: SchemaRef,
    include_geometry: bool,
    attrs: Vec<(String, DataType)>,
    batch_sizer: plenora_io_core::AdaptiveBatchSizer,
    /// Cursore keyset: `None` prima della prima pagina, poi rowid dell’ultimo record osservato.
    /// Ammette anche rowid zero e negativi.
    last_rowid: Option<i64>,
    /// SRS ID di tabella per il confronto con ogni feature.
    layer_srs_id: i32,
    layer: LayerContract,
    /// Perdite osservate leggendo: conteggi per categoria ed esempi bounded.
    loss: LossReport,
    /// Coppie (campo, categoria) già illustrate da un esempio: gli esempi sono
    /// bounded e non devono ripetersi a ogni riga.
    reported: BTreeSet<(String, &'static str)>,
}

impl GpkgReader {
    /// L'indice di una colonna in `schema.fields()`, risolto dal nome.
    ///
    /// E' la stessa sequenza che indicizzano gli altri `field_index`, quindi il
    /// numero e' confrontabile con i loro. `None` se lo schema non ha una
    /// colonna con quel nome, che sarebbe un'incoerenza da dichiarare altrove
    /// e non da nascondere qui con uno zero.
    ///
    /// Il chiamante lo calcola **prima** di `self.loss.add_example`: dentro
    /// l'argomento sarebbe un prestito di `self` dentro un prestito mutabile.
    /// L'esempio **redatto** di una coercizione osservata su una colonna.
    ///
    /// Il nome della colonna non entra: al suo posto c'e' l'indice, e
    /// `dettaglio` viene dal nostro vocabolario di coercizioni, non dal file.
    /// Si costruisce **prima** di `self.loss.add_example`, perche' dentro
    /// l'argomento sarebbe un prestito di `self` dentro un prestito mutabile.
    fn esempio_di_coercizione(
        &self,
        nome: &str,
        categoria: &str,
        dettaglio: &str,
    ) -> plenora_io_core::loss::LossExample {
        plenora_io_core::loss::LossExample {
            category: categoria.to_owned(),
            posizione: plenora_io_core::loss::Posizione {
                layer_index: None,
                field_index: self.indice_nello_schema(nome),
                type_class: None,
            },
            context: dettaglio.to_owned(),
        }
    }

    fn indice_nello_schema(&self, nome: &str) -> Option<u64> {
        self.layer
            .contract
            .schema
            .fields()
            .iter()
            .position(|campo| campo.name() == nome)
            .map(plenora_io_core::driver::saturating_u64)
    }
}

/// Il mutex della connessione e' avvelenato: un lettore e' uscito in panico
/// con il lock preso. Nessun dato del file entra nel messaggio.
fn connessione_non_disponibile<T>(_: std::sync::PoisonError<T>) -> PlenoraIoError {
    err(&PublicMessage::Curated(
        "connessione GeoPackage non disponibile",
    ))
}

impl GpkgReader {
    #[allow(
        clippy::significant_drop_tightening,
        reason = "lo statement e le righe prendono in prestito il lock: si rilascia alla fine del blocco della pagina, non prima"
    )]
    fn read_page(&mut self) -> Result<Option<RecordBatch>> {
        let mut geom = BinaryBuilder::new();
        let mut attr_builders: Vec<ColBuilder> = self
            .attrs
            .iter()
            .map(|(_, dt)| ColBuilder::new(dt))
            .collect();
        let mut count = 0usize;
        // Prima della prima pagina il massimo osservato non esiste. Diventa
        // `Some(rowid)` non appena una riga viene letta e serve poi come
        // nuovo cursore keyset e come guardia anti-loop.
        let mut max_rowid: Option<i64> = self.last_rowid;
        // Clamp identico al precedente `min(i64::MAX as usize) as i64`, senza
        // cast: il LIMIT SQL satura a i64::MAX invece di avvolgersi.
        let limit =
            // Motivo fallback: Satura il limite SQL al massimo rappresentabile.
            i64::try_from((self.batch_sizer.rows() as u64).min(self.remaining)).unwrap_or(i64::MAX);
        {
            let conn = self.conn.lock().map_err(connessione_non_disponibile)?;
            let mut stmt = conn.prepare_cached(&self.sql).map_err(sql_err)?;
            let mut rows = match self.spatial_hint {
                Some(bbox) => stmt.query(rusqlite::params![
                    self.last_rowid,
                    limit,
                    bbox.minx,
                    bbox.maxx,
                    bbox.miny,
                    bbox.maxy,
                ]),
                None => stmt.query(rusqlite::params![self.last_rowid, limit]),
            }
            .map_err(sql_err)?;
            while let Some(row) = rows.next().map_err(sql_err)? {
                let rowid: i64 = row.get(0).map_err(sql_err)?;
                // `Option::max` conserva il maggiore per confronto totale su i64.
                max_rowid = Some(max_rowid.map_or(rowid, |current| current.max(rowid)));
                let mut column = 1;
                if self.include_geometry {
                    match row.get_ref(column).map_err(sql_err)? {
                        ValueRef::Null => geom.append_null(),
                        ValueRef::Blob(b) => {
                            let header = parse_gpkg_header(b)?;
                            // Finding #7: SRS discordante fra header per-feature
                            // e dichiarazione di tabella e' un GeoPackage non
                            // conforme: proseguire etichetterebbe le coordinate
                            // con il CRS sbagliato. Fail-closed anche nel caso
                            // simmetrico di layer con srs_id "undefined" (0/-1):
                            // il file dichiara di essere consistente, se non lo
                            // e' non spetta al reader inventare quale delle due
                            // dichiarazioni sia autoritativa.
                            if header.srs_id != self.layer_srs_id {
                                // I due `srs_id` vengono entrambi dal file.
                                return Err(err(&PublicMessage::Curated(
                                "SRS per-feature discordante da quello del layer; GeoPackage non conforme",
                            )));
                            }
                            geom.append_value(header.payload);
                        }
                        _ => {
                            return Err(err(&PublicMessage::Curated(
                                "colonna geometria non è un BLOB",
                            )))
                        }
                    }
                    column += 1;
                }
                for (i, b) in attr_builders.iter_mut().enumerate() {
                    let Some(coercion) = b.append(row.get_ref(column + i).map_err(sql_err)?) else {
                        continue;
                    };
                    let category = coercion.category();
                    self.loss.record(category, 1);
                    let name = self.attrs[i].0.clone();
                    let esempio = self.esempio_di_coercizione(&name, category, coercion.detail());
                    if self.reported.insert((name.clone(), category)) {
                        self.loss.add_example(esempio);
                    }
                }
                count += 1;
            }
        }
        if count == 0 {
            controlla_companion(&self.sqlite_path)?;
            return Ok(None);
        }
        // La paginazione e' keyset su `rowid`: ogni pagina riparte da
        // `WHERE rowid > last_rowid`. Se il massimo osservato non supera il
        // cursore, la pagina successiva sarebbe identica a questa e il reader
        // non terminerebbe mai.
        //
        // Su un GeoPackage sano non puo' accadere: la clausola garantisce
        // `rowid > last_rowid` per ogni riga restituita. Su un file corrotto
        // si': SQLite confronta la chiave del b-tree, mentre il valore
        // restituito viene dal record, e i due possono divergere. Trovato dal
        // fuzzing con un file di 32 KiB che restituiva all'infinito la stessa
        // riga con `rowid` riportato 0, portando il processo oltre 4 GiB
        // residenti — non per una singola allocazione, ma per milioni di
        // iterazioni che allocano e liberano.
        //
        // Fail-closed: un file che non permette di avanzare e' incoerente, e
        // proseguire produrrebbe righe duplicate all'infinito. Con cursore
        // `Option<i64>` la guardia deve considerare `None` (prima pagina):
        // se una prima pagina non produce alcun rowid oltre nessun cursore,
        // il caso `count == 0` sopra ha gia' restituito Ok(None). Qui siamo
        // dopo che almeno una riga e' stata osservata, quindi `max_rowid` e'
        // sempre `Some(_)`. La guardia scatta se il cursore precedente esiste
        // ed e' >= del nuovo massimo.
        let Some(observed_max) = max_rowid else {
            return Err(err(&PublicMessage::Curated(
                "paginazione bloccata: pagina non vuota senza rowid osservato; \
                 il GeoPackage e' incoerente",
            )));
        };
        if let Some(previous) = self.last_rowid {
            if observed_max <= previous {
                // I rowid vengono dal file: nel messaggio resta la
                // condizione, che e' cio' che il chiamante non puo' dedurre.
                return Err(err(&PublicMessage::Curated(
                    "paginazione bloccata: il rowid massimo non supera il cursore; il GeoPackage e' incoerente",
                )));
            }
        }
        self.last_rowid = Some(observed_max);
        let mut arrays: Vec<ArrayRef> =
            Vec::with_capacity(usize::from(self.include_geometry) + attr_builders.len());
        if self.include_geometry {
            arrays.push(Arc::new(geom.finish()));
        }
        for b in attr_builders {
            arrays.push(b.finish());
        }
        let options = RecordBatchOptions::new().with_row_count(Some(count));
        let batch = RecordBatch::try_new_with_options(self.schema.clone(), arrays, &options)
            .map_err(|_| {
                err(&PublicMessage::Curated(
                    "costruzione del RecordBatch fallita",
                ))
            })?;
        self.batch_sizer.observe(&batch);
        Ok(Some(batch))
    }
}

impl LayerReader for GpkgReader {
    fn contract(&self) -> &LayerContract {
        &self.layer
    }

    fn loss_report(&self) -> LossReport {
        self.loss.clone()
    }

    fn next_batch(&mut self) -> Result<Option<RecordBatch>> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let batch = self.read_page()?;
        if let Some(batch) = &batch {
            self.remaining = self.remaining.saturating_sub(batch.num_rows() as u64);
        }
        Ok(batch)
    }
}

enum ColBuilder {
    I64(Int64Builder),
    F64(Float64Builder),
    Str(StringBuilder),
    Bin(BinaryBuilder),
}

impl ColBuilder {
    fn new(dt: &DataType) -> Self {
        match dt {
            DataType::Int64 => Self::I64(Int64Builder::new()),
            DataType::Float64 => Self::F64(Float64Builder::new()),
            DataType::Binary => Self::Bin(BinaryBuilder::new()),
            _ => Self::Str(StringBuilder::new()),
        }
    }
    /// Restituisce la coercizione applicata, se il valore non era già
    /// rappresentabile nel tipo dichiarato dal contratto. Il chiamante la
    /// registra nel `LossReport`: la conversione resta quella storica, ma non
    /// e' piu' silenziosa (`PRODUCT.md § LossReport`).
    fn append(&mut self, v: ValueRef) -> Option<Coercion> {
        match self {
            Self::I64(b) => match v {
                ValueRef::Integer(i) => {
                    b.append_value(i);
                    None
                }
                // SQLite e' tipizzato dinamicamente: un REAL puo' arrivare in
                // una colonna dichiarata INTEGER anche in un file legittimo.
                ValueRef::Real(r) => {
                    if !r.is_finite() {
                        // Un NaN convertito con `as i64` diventerebbe 0: un
                        // valore plausibile e falso. Si scarta, come fa
                        // `driver-xls` con la guardia `is_finite`.
                        b.append_null();
                        return Some(Coercion::NonFiniteDiscarded);
                    }
                    // `as` satura ai limiti di i64 e tronca verso zero: e' la
                    // conversione storica e non va cambiata, ma i due casi
                    // vanno distinti perche' la perdita e' di natura diversa.
                    let saturated = !(-SATURATION_BOUND..SATURATION_BOUND).contains(&r);
                    #[allow(clippy::cast_possible_truncation)]
                    b.append_value(r as i64);
                    if saturated {
                        Some(Coercion::RealSaturated)
                    } else if r.fract() == 0.0 && !(r == 0.0 && r.is_sign_negative()) {
                        None
                    } else {
                        Some(Coercion::RealTruncated)
                    }
                }
                _ => {
                    b.append_null();
                    (v != ValueRef::Null).then_some(Coercion::IncompatibleStorage)
                }
            },
            Self::F64(b) => match v {
                ValueRef::Real(r) => {
                    b.append_value(r);
                    None
                }
                // Colonna dichiarata REAL: l'INTEGER SQLite viene rappresentato
                // in f64. Oltre 2^53 la precisione unitaria si perde, ed e' la
                // stessa condizione che `driver-shp` registra sui Numeric DBF.
                ValueRef::Integer(i) => {
                    #[allow(clippy::cast_precision_loss)]
                    let value = i as f64;
                    b.append_value(value);
                    (value.abs() >= FIRST_F64_INTEGER_WITHOUT_UNIT_PRECISION)
                        .then_some(Coercion::IntegerPrecisionUnverifiable)
                }
                _ => {
                    b.append_null();
                    (v != ValueRef::Null).then_some(Coercion::IncompatibleStorage)
                }
            },
            Self::Str(b) => {
                match v {
                    ValueRef::Text(t) => {
                        if let Ok(text) = std::str::from_utf8(t) {
                            b.append_value(text);
                        } else {
                            b.append_value(String::from_utf8_lossy(t));
                            return Some(Coercion::InvalidUtf8);
                        }
                    }
                    // La rappresentazione testuale di un intero o di un reale
                    // e' fedele: nessuna perdita da dichiarare.
                    ValueRef::Integer(i) => b.append_value(i.to_string()),
                    ValueRef::Real(r) => b.append_value(r.to_string()),
                    // NULL e BLOB in colonna testuale: nessuna transcodifica
                    // implicita, si scrive null.
                    ValueRef::Null => b.append_null(),
                    ValueRef::Blob(_) => {
                        b.append_null();
                        return Some(Coercion::IncompatibleStorage);
                    }
                }
                None
            }
            Self::Bin(b) => {
                match v {
                    ValueRef::Blob(x) => b.append_value(x),
                    ValueRef::Null => b.append_null(),
                    _ => {
                        b.append_null();
                        return Some(Coercion::IncompatibleStorage);
                    }
                }
                None
            }
        }
    }
    fn finish(mut self) -> ArrayRef {
        match &mut self {
            Self::I64(b) => Arc::new(b.finish()),
            Self::F64(b) => Arc::new(b.finish()),
            Self::Str(b) => Arc::new(b.finish()),
            Self::Bin(b) => Arc::new(b.finish()),
        }
    }
}

// --- scrittura (transazione + streaming) -----------------------------------

struct ActiveLayer {
    geom_idx: Option<usize>,
    insert_sql: String,
    srs_id: i32,
}

struct GpkgWriter {
    metadata_check: plenora_io_core::property_plan::NativeMetadataCheck,
    loss: LossReport,
    staging: StagedFile,
    conn: Option<Connection>,
    layers: Vec<ActiveLayer>,
    // La quota WKB **configurata**, non il default. `wkb_shape` scende nei
    // Motivo default WKB: Ingresso del fuzzer con input gia limitato dall harness; nessun dataset o quota utente.
    // figli e ne pretende i tetti; prenderli da `WkbLimits::default()` avrebbe
    // riportato indietro cio' che S5 e S5.1 hanno portato fino alla
    // validazione del batch -- un `--max-wkb-cell-bytes` piu' stretto sarebbe
    // stato applicato in lettura e ignorato qui.
    limiti_wkb: WkbLimits,
}

impl Drop for GpkgWriter {
    fn drop(&mut self) {
        // Su Windows il tempfile non può essere rimosso finché SQLite mantiene
        // aperto il file: l'ordine esplicito garantisce abort senza residui.
        drop(self.conn.take());
    }
}

impl FormatWriter for GpkgWriter {
    fn write(&mut self, batch: &RecordBatch) -> Result<()> {
        self.write_to_layer(LayerId(0), batch)
    }

    fn write_to_layer(&mut self, layer: LayerId, batch: &RecordBatch) -> Result<()> {
        let conn = self
            .conn
            .as_ref()
            .ok_or_else(|| err(&PublicMessage::Curated("writer chiuso")))?;
        let a = self
            .layers
            .get(layer.0 as usize)
            .ok_or_else(|| plenora_io_model::error_table::Situation::MissingLayer.error())?;
        insert_batch(conn, a, batch, &self.limiti_wkb)
    }

    fn finish(mut self: Box<Self>) -> Result<Published> {
        let conn = self
            .conn
            .take()
            .ok_or_else(|| err(&PublicMessage::Curated("writer già chiuso")))?;
        conn.execute_batch("COMMIT").map_err(sql_err)?;
        drop(conn);
        self.loss.merge(&self.metadata_check.compare(
            &GpkgDriver,
            NativeDriver::Gpkg,
            self.staging.path()?,
        )?);
        let (bytes, outcome) = self.staging.publish()?;
        Ok(Published {
            bytes,
            loss: self.loss.clone(),
            fidelity: plenora_io_core::FidelityAssessment::lossless(),
            outcome,
        })
    }
}

fn insert_batch(
    conn: &Connection,
    a: &ActiveLayer,
    batch: &RecordBatch,
    limiti_wkb: &WkbLimits,
) -> Result<()> {
    let geom_col = a
        .geom_idx
        .map(|i| {
            batch
                .column(i)
                .as_any()
                .downcast_ref::<BinaryArray>()
                .ok_or_else(|| err(&PublicMessage::Curated("colonna geometria non binaria")))
        })
        .transpose()?;
    let attr_idx: Vec<usize> = (0..batch.num_columns())
        .filter(|i| Some(*i) != a.geom_idx)
        .collect();
    let mut stmt = conn.prepare_cached(&a.insert_sql).map_err(sql_err)?;
    let cells = driver_common::ValidatedArray::columns(batch.columns())?;
    let mut geometry_blob = Vec::new();
    for row in 0..batch.num_rows() {
        geometry_blob.clear();
        let geometry = if let Some(geom_col) = geom_col.filter(|g| !g.is_null(row)) {
            let payload = geom_col.value(row);
            // Finding #12 follow-up review 2026-08-15: `wkb_shape` fallisce
            // chiuso su payload troncati o byte-order/flavor non validi.
            // Un WKB ambiguo non viene scritto con un flag "empty"
            // arbitrario: la feature viene rifiutata a monte del publish.
            let shape = wkb_shape(payload, limiti_wkb)?;
            geometry_blob.extend_from_slice(&gpkg_header(a.srs_id, shape.is_empty()));
            geometry_blob.extend_from_slice(payload);
            Some(geometry_blob.as_slice())
        } else {
            None
        };
        execute_insert_row(
            &mut stmt,
            batch,
            &cells,
            &attr_idx,
            row,
            a.geom_idx
                .map(|_| geometry.map_or(BorrowedSqlValue::Null, BorrowedSqlValue::Blob)),
        )?;
    }
    Ok(())
}

fn execute_insert_row(
    statement: &mut Statement<'_>,
    batch: &RecordBatch,
    cells: &[driver_common::ValidatedArray],
    attribute_indices: &[usize],
    row: usize,
    geometry: Option<BorrowedSqlValue<'_>>,
) -> Result<()> {
    let mut params = Vec::with_capacity(1 + attribute_indices.len());
    if let Some(geometry) = geometry {
        params.push(geometry);
    }
    for &index in attribute_indices {
        let value = sql_scalar(cells[index].scalar(row)?, cells[index].data_type())?;
        affinity::validate_value(batch.schema().field(index), &value)?;
        params.push(value);
    }
    statement
        .execute(rusqlite::params_from_iter(params.iter()))
        .map_err(sql_err)?;
    Ok(())
}

#[derive(Debug, PartialEq)]
enum BorrowedSqlValue<'a> {
    Null,
    Integer(i64),
    Real(f64),
    Text(&'a str),
    Blob(&'a [u8]),
}

impl ToSql for BorrowedSqlValue<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Null => ToSqlOutput::Borrowed(ValueRef::Null),
            Self::Integer(value) => ToSqlOutput::Borrowed(ValueRef::Integer(*value)),
            Self::Real(value) => ToSqlOutput::Borrowed(ValueRef::Real(*value)),
            Self::Text(value) => ToSqlOutput::Borrowed(ValueRef::Text(value.as_bytes())),
            Self::Blob(value) => ToSqlOutput::Borrowed(ValueRef::Blob(value)),
        })
    }
}

#[cfg(test)]
fn arrow_cell_to_sql_ref(array: &ArrayRef, row: usize) -> Result<BorrowedSqlValue<'_>> {
    if array.is_null(row) {
        return Ok(BorrowedSqlValue::Null);
    }
    let a = array.as_any();
    macro_rules! signed_integer {
        ($array:ty) => {
            if let Some(values) = a.downcast_ref::<$array>() {
                return Ok(BorrowedSqlValue::Integer(i64::from(values.value(row))));
            }
        };
    }
    signed_integer!(Int8Array);
    signed_integer!(Int16Array);
    signed_integer!(Int32Array);
    signed_integer!(Int64Array);
    macro_rules! unsigned_integer {
        ($array:ty) => {
            if let Some(values) = a.downcast_ref::<$array>() {
                return Ok(BorrowedSqlValue::Integer(i64::from(values.value(row))));
            }
        };
    }
    unsigned_integer!(UInt8Array);
    unsigned_integer!(UInt16Array);
    unsigned_integer!(UInt32Array);
    if let Some(values) = a.downcast_ref::<UInt64Array>() {
        let value = i64::try_from(values.value(row)).map_err(|_| {
            err(&PublicMessage::Curated(
                "UInt64 oltre i64::MAX non rappresentabile come INTEGER GeoPackage",
            ))
        })?;
        return Ok(BorrowedSqlValue::Integer(value));
    }
    if let Some(x) = a.downcast_ref::<Float16Array>() {
        let value = f64::from(f32::from(x.value(row)));
        if !value.is_finite() {
            return Err(err(&PublicMessage::Curated(
                "Float16 non finito non rappresentabile in GeoPackage",
            )));
        }
        return real_to_sql_ref(value);
    }
    if let Some(x) = a.downcast_ref::<Float32Array>() {
        let value = f64::from(x.value(row));
        if !value.is_finite() {
            return Err(err(&PublicMessage::Curated(
                "Float32 non finito non rappresentabile in GeoPackage",
            )));
        }
        return real_to_sql_ref(value);
    }
    if let Some(x) = a.downcast_ref::<Float64Array>() {
        let value = x.value(row);
        if !value.is_finite() {
            return Err(err(&PublicMessage::Curated(
                "Float64 non finito non rappresentabile in GeoPackage",
            )));
        }
        return real_to_sql_ref(value);
    }
    if let Some(x) = a.downcast_ref::<BooleanArray>() {
        return Ok(BorrowedSqlValue::Integer(i64::from(x.value(row))));
    }
    if let Some(x) = a.downcast_ref::<StringArray>() {
        return Ok(BorrowedSqlValue::Text(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<LargeStringArray>() {
        return Ok(BorrowedSqlValue::Text(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<StringViewArray>() {
        return Ok(BorrowedSqlValue::Text(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<BinaryArray>() {
        return Ok(BorrowedSqlValue::Blob(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<LargeBinaryArray>() {
        return Ok(BorrowedSqlValue::Blob(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<BinaryViewArray>() {
        return Ok(BorrowedSqlValue::Blob(x.value(row)));
    }
    if let Some(x) = a.downcast_ref::<FixedSizeBinaryArray>() {
        return Ok(BorrowedSqlValue::Blob(x.value(row)));
    }
    Err(plenora_io_core::capabilities::unsupported_arrow_type(
        array.data_type(),
    ))
}

fn sql_scalar<'a>(
    scalar: driver_common::scalar::Scalar<'a>,
    data_type: &DataType,
) -> Result<BorrowedSqlValue<'a>> {
    use driver_common::scalar::Scalar;
    Ok(match scalar {
        Scalar::Null => BorrowedSqlValue::Null,
        Scalar::Signed(v) => BorrowedSqlValue::Integer(v),
        Scalar::Unsigned(v) => BorrowedSqlValue::Integer(i64::try_from(v).map_err(|_| {
            err(&PublicMessage::Curated(
                "UInt64 oltre i64::MAX non rappresentabile come INTEGER GeoPackage",
            ))
        })?),
        Scalar::Boolean(v) => BorrowedSqlValue::Integer(i64::from(v)),
        Scalar::Float(v) => {
            if !v.is_finite() {
                return Err(err(&PublicMessage::Curated(match data_type {
                    DataType::Float16 => "Float16 non finito non rappresentabile in GeoPackage",
                    DataType::Float32 => "Float32 non finito non rappresentabile in GeoPackage",
                    _ => "Float64 non finito non rappresentabile in GeoPackage",
                })));
            }
            real_to_sql_ref(v)?
        }
        Scalar::Text(v) => BorrowedSqlValue::Text(v),
        Scalar::Binary(v) => BorrowedSqlValue::Blob(v),
        Scalar::Other => {
            return Err(plenora_io_core::capabilities::unsupported_arrow_type(
                data_type,
            ))
        }
    })
}

// --- helpers comuni --------------------------------------------------------

fn real_to_sql_ref(value: f64) -> Result<BorrowedSqlValue<'static>> {
    if value == 0.0 && value.is_sign_negative() {
        return Err(err(&PublicMessage::Curated(
            "zero negativo non rappresentabile senza perdita del segno in REAL GeoPackage",
        )));
    }
    Ok(BorrowedSqlValue::Real(value))
}

struct FeatureTable {
    data_type: String,
    table: String,
    geom_col: String,
    srs_id: i64,
    geometry_type_name: String,
    z: i64,
    m: i64,
}

fn valid_bbox(bbox: &Bbox) -> bool {
    bbox.minx.is_finite()
        && bbox.miny.is_finite()
        && bbox.maxx.is_finite()
        && bbox.maxy.is_finite()
        && bbox.minx <= bbox.maxx
        && bbox.miny <= bbox.maxy
}

fn registered_rtree(conn: &Connection, table: &str, geom_col: &str) -> Result<Option<String>> {
    if !sqlite_table_exists(conn, "gpkg_extensions")? {
        return Ok(None);
    }
    let registered = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM gpkg_extensions
             WHERE table_name = ?1 AND column_name = ?2
               AND extension_name = 'gpkg_rtree_index'
         )",
        rusqlite::params![table, geom_col],
        |row| row.get::<_, bool>(0),
    );
    if !matches!(registered, Ok(true)) {
        return Ok(None);
    }

    let rtree = format!("rtree_{table}_{geom_col}");
    if !sqlite_table_exists(conn, &rtree)? {
        return Ok(None);
    }
    let quoted = format!("\"{}\"", rtree.replace('"', "\"\""));
    let Ok(mut statement) = conn.prepare(&format!("PRAGMA table_info({quoted})")) else {
        return Ok(None);
    };
    let Ok(columns) = statement.query_map([], |row| row.get::<_, String>(1)) else {
        return Ok(None);
    };
    let mut names = Vec::new();
    for column in columns {
        let Ok(column) = column else {
            return Ok(None);
        };
        names.push(column.to_ascii_lowercase());
    }
    let expected = ["id", "minx", "maxx", "miny", "maxy"];
    if expected.iter().all(|name| names.iter().any(|n| n == name)) {
        Ok(Some(rtree))
    } else {
        Ok(None)
    }
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1
         )",
        [table],
        |row| row.get(0),
    )
    .map_err(sql_err)
}

fn object_error(reason: plenora_io_model::CapabilityReason) -> PlenoraIoError {
    PlenoraIoError::capability_redatta(
        "gpkg",
        None,
        reason,
        &PublicMessage::Curated("oggetto GeoPackage non leggibile; consultare il motivo tipizzato"),
    )
}

fn validate_object(conn: &Connection, table: &FeatureTable) -> Result<()> {
    use plenora_io_model::CapabilityReason as R;
    let duplicates: i64 = conn
        .query_row(
            "SELECT count(*) FROM gpkg_contents WHERE table_name = ?1 COLLATE NOCASE",
            [&table.table],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    if duplicates != 1 {
        return Err(object_error(R::ObjectCatalogConflict));
    }
    let kind: Option<String> = conn.query_row(
        "SELECT type FROM sqlite_master WHERE name = ?1 COLLATE NOCASE AND type IN ('table','view')",
        [&table.table], |r| r.get(0)).optional().map_err(sql_err)?;
    match kind.as_deref() {
        None => return Err(object_error(R::ObjectMissing)),
        Some("view") => return Err(object_error(R::ObjectView)),
        _ => {}
    }
    match table.data_type.as_str() {
        "attributes" => {
            return if table.geom_col.is_empty() {
                Ok(())
            } else {
                Err(object_error(R::ObjectCatalogConflict))
            }
        }
        "tiles" => return Err(object_error(R::ObjectTiles)),
        "features" => {}
        _ => return Err(object_error(R::TypeNotRepresentable)),
    }
    if !sqlite_table_exists(conn, "gpkg_geometry_columns")? {
        return Err(object_error(R::ObjectGeometryColumnMissing));
    }
    let geometries: i64 = conn
        .query_row(
            "SELECT count(*) FROM gpkg_geometry_columns WHERE table_name = ?1 COLLATE NOCASE",
            [&table.table],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    if geometries > 1 {
        return Err(object_error(R::ObjectCatalogConflict));
    }
    let mut stmt = conn
        .prepare("SELECT name, type, pk FROM pragma_table_info(?1)")
        .map_err(sql_err)?;
    let cols = stmt
        .query_map([&table.table], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .map_err(sql_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql_err)?;
    if !cols
        .iter()
        .any(|(name, _, _)| name.eq_ignore_ascii_case(&table.geom_col))
    {
        return Err(object_error(R::ObjectGeometryColumnMissing));
    }
    let pk: Vec<_> = cols.iter().filter(|(_, _, pk)| *pk > 0).collect();
    if pk.len() > 1
        || pk
            .iter()
            .any(|(_, typ, _)| !typ.eq_ignore_ascii_case("INTEGER"))
    {
        return Err(object_error(R::ObjectPrimaryKey));
    }
    Ok(())
}

fn feature_tables(conn: &Connection) -> Result<Vec<FeatureTable>> {
    let sql = if sqlite_table_exists(conn, "gpkg_geometry_columns")? {
        "SELECT c.table_name, c.data_type, COALESCE(g.column_name,''), COALESCE(g.srs_id,0),
                COALESCE(g.geometry_type_name,''), COALESCE(g.z,0), COALESCE(g.m,0)
         FROM gpkg_contents c LEFT JOIN gpkg_geometry_columns g ON g.rowid = (
            SELECT min(g2.rowid) FROM gpkg_geometry_columns g2
            WHERE g2.table_name = c.table_name COLLATE NOCASE)
         ORDER BY c.table_name COLLATE BINARY"
    } else {
        "SELECT table_name, data_type, '', 0, '', 0, 0 FROM gpkg_contents ORDER BY table_name COLLATE BINARY"
    };
    let mut stmt = conn.prepare(sql).map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(FeatureTable {
                table: r.get(0)?,
                data_type: r.get(1)?,
                geom_col: r.get(2)?,
                srs_id: r.get(3)?,
                geometry_type_name: r.get(4)?,
                z: r.get(5)?,
                m: r.get(6)?,
            })
        })
        .map_err(sql_err)?;
    let mut objects = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(sql_err)?;
    let mut unregistered = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table','view')
         AND name NOT LIKE 'gpkg_%' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'rtree_%'
         AND NOT EXISTS (SELECT 1 FROM gpkg_contents WHERE table_name = name COLLATE NOCASE)",
        )
        .map_err(sql_err)?;
    for name in unregistered
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(sql_err)?
    {
        objects.push(FeatureTable {
            table: name.map_err(sql_err)?,
            data_type: "attributes".to_owned(),
            geom_col: String::new(),
            srs_id: 0,
            geometry_type_name: String::new(),
            z: 0,
            m: 0,
        });
    }
    objects.sort_by(|left, right| left.table.cmp(&right.table));
    Ok(objects)
}

const fn gpkg_dimensions(z: i64, m: i64) -> CoordinateDimensions {
    match (z, m) {
        (0, 0) => CoordinateDimensions::Xy,
        (1, 0) => CoordinateDimensions::Xyz,
        (0, 1) => CoordinateDimensions::Xym,
        (1, 1) => CoordinateDimensions::Xyzm,
        // GeoPackage usa 2 per "optional": non attesta che l'ordinata sia
        // presente in ogni geometria, quindi il contratto runtime resta
        // deliberatamente Unknown invece di inventare XYZ/XYZM.
        _ => CoordinateDimensions::Unknown,
    }
}

/// Inferisce i tipi geometrici presenti con una scansione O(righe), memoria O(tipi distinti), quota
/// righe e limiti WKB per cella.
///
/// Conserva inferenza e quote native; differisce il nuovo rifiuto strutturale
/// finche le verifiche del catalogo hanno mantenuto la propria precedenza.
fn tipi_geometrici_osservati(
    conn: &Connection,
    tabella: &str,
    colonna: &str,
    max_righe: usize,
    limiti: &plenora_io_model::limits::WkbLimits,
    infer_types: bool,
) -> Result<(Vec<GeometryType>, Option<PlenoraIoError>)> {
    use driver_common::wkb_visit::VisitError;

    let sql = format!(
        "SELECT \"{}\" FROM \"{}\" WHERE \"{}\" IS NOT NULL LIMIT {}",
        colonna.replace('"', "\"\""),
        tabella.replace('"', "\"\""),
        colonna.replace('"', "\"\""),
        max_righe,
    );
    let mut statement = conn.prepare(&sql).map_err(sql_err)?;
    let mut righe = statement.query([]).map_err(sql_err)?;
    let mut visti = BTreeSet::new();
    let mut strict_error = None;
    while let Some(riga) = righe.next().map_err(sql_err)? {
        let blob = if infer_types {
            std::borrow::Cow::Owned(riga.get::<_, Vec<u8>>(0).map_err(sql_err)?)
        } else if let ValueRef::Blob(blob) = riga.get_ref(0).map_err(sql_err)? {
            std::borrow::Cow::Borrowed(blob)
        } else {
            // Un tipo SQLite incompatibile conserva la diagnostica del reader.
            continue;
        };
        let Ok(payload) = strip_gpkg_header(&blob) else {
            continue;
        };
        // 11.0.0: i difetti strutturali si rilevano gia' durante inspect.
        // Le quote configurate mantengono invece la precedenza e la fase del reader.
        match driver_common::wkb_visit::visit(payload, limiti, DESCRIPTOR.wkb_visit_policy()) {
            Err(VisitError::Quota(_)) => continue,
            Err(VisitError::Depth)
                if limiti.max_depth < DESCRIPTOR.wkb_visit_policy().max_depth =>
            {
                continue
            }
            Err(error) => {
                strict_error.get_or_insert_with(|| {
                    error.into_error(err, plenora_io_model::ErrorPhase::Read)
                });
            }
            Ok(_) => {}
        }
        if !infer_types {
            continue;
        }
        if let Ok(ispezione) = plenora_io_model::wkb::inspect_wkb(payload, limiti) {
            visti.insert(ispezione.geometry_type);
        }
    }
    Ok((visti.into_iter().collect(), strict_error))
}

fn gpkg_geometry_type(name: &str) -> Option<GeometryType> {
    Some(match name.to_ascii_uppercase().as_str() {
        "POINT" => GeometryType::Point,
        "LINESTRING" => GeometryType::LineString,
        "POLYGON" => GeometryType::Polygon,
        "MULTIPOINT" => GeometryType::MultiPoint,
        "MULTILINESTRING" => GeometryType::MultiLineString,
        "MULTIPOLYGON" => GeometryType::MultiPolygon,
        "GEOMETRYCOLLECTION" => GeometryType::GeometryCollection,
        // "GEOMETRY" (tipo generico) e ogni altro nome non vincolano il
        // contratto: nessun tipo esatto viene dichiarato.
        _ => return None,
    })
}

/// Il segnaposto di un layer il cui CRS non si risolve: contratto vuoto, senza
/// geometria, che `rifiuto_del_layer` impedisce di leggere e di descrivere.
fn layer_rifiutato(layer_id: LayerId, table_meta: FeatureTable) -> (LayerContract, LayerRead) {
    (
        LayerContract {
            id: layer_id,
            name: table_meta.table.clone(),
            contract: DataContract::new(Arc::new(Schema::empty()), None),
        },
        LayerRead {
            properties: None,
            native_loss: LossReport::default(),
            rtree_table: None,
            table: table_meta.table,
            geom_col: table_meta.geom_col,
            schema: Arc::new(Schema::empty()),
            attrs: Vec::new(),
            layer_srs_id: 0,
        },
    )
}

fn crs_for(conn: &Connection, srs_id: i64) -> Result<ResolvedCrs> {
    use plenora_io_model::crs_definizione::MAX_BYTE_DEFINIZIONE_CRS;
    // La definizione si legge solo entro una guardia: `SQLite` ne misura i
    // byte e non la consegna se la supera. Fino al 24/10 si leggeva intera, e
    // 8 MiB costavano 700 MB di picco nel lettore stretto.
    //
    // La guardia e' grossolana, e il tetto esatto si applica dopo, in Rust,
    // sul testo UTF-8. `CAST(definition AS BLOB)` misura i byte **nella
    // codifica del database**: fino alla rilettura 10 la guardia era il tetto
    // stesso, e in un database UTF-16 una definizione ASCII di 600 KB (1,2 MB
    // in UTF-16) si rifiutava sotto il tetto di 1 MiB UTF-8, mentre una CJK ne
    // passava circa una volta e mezza. Un testo che sta nel tetto in UTF-8
    // misura al piu' il doppio in UTF-16 (ogni carattere da 1 byte UTF-8 ne
    // prende 2; da 2 o 3 byte, 2; da 4, 4): la guardia a due volte il tetto
    // non ne scarta nessuno, e tiene il picco di lettura a 2 MiB.
    // Il valore entra nel testo della query da una costante, non da un valore
    // letto: `rusqlite` non lega un `usize`.
    const GUARDIA_SQL: usize = 2 * MAX_BYTE_DEFINIZIONE_CRS;
    if matches!(srs_id, 0 | -1) {
        return Ok(ResolvedCrs::new(
            None,
            plenora_io_model::crs::CrsKind::Unknown,
            None,
        ));
    }

    let sql = format!(
        "SELECT organization, organization_coordsys_id, \
         CASE WHEN length(CAST(definition AS BLOB)) <= {GUARDIA_SQL} \
         THEN definition END, definition IS NULL \
         FROM gpkg_spatial_ref_sys WHERE srs_id = ?1"
    );
    let row: rusqlite::Result<(String, i64, Option<String>, bool)> =
        conn.query_row(&sql, [srs_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        });
    let oltre_il_tetto = || {
        let mut errore = PlenoraIoError::limite_redatto(&PublicMessage::CuratedWith(
            "GeoPackage: la definizione di gpkg_spatial_ref_sys supera il tetto, byte",
            NumeroStrutturale::Limite(driver_common::saturating_u64(MAX_BYTE_DEFINIZIONE_CRS)),
        ));
        errore.driver = Some("gpkg".to_owned());
        Err(errore)
    };
    match row {
        Ok((_, _, None, false)) => oltre_il_tetto(),
        // Il tetto esatto, sui byte UTF-8 del testo cosi' come e' scritto, BOM
        // compreso: la stessa misura che la guardia faceva in un database UTF-8.
        Ok((_, _, Some(def), false)) if def.len() > MAX_BYTE_DEFINIZIONE_CRS => oltre_il_tetto(),
        Ok((org, code, Some(def), false)) => {
            // Un BOM iniziale non fa parte della definizione.
            let def = plenora_io_model::crs_definizione::senza_bom(def);
            let id = format!("{}:{}", org.to_ascii_uppercase(), code);
            if org.eq_ignore_ascii_case("NONE") {
                let raw = RawCrs::new(
                    format!("GeoPackage srs_id={srs_id}; definition={def}"),
                    Some(id),
                );
                return Err(PlenoraIoError::crs_non_risolto_redatto("gpkg", &raw));
            }
            let definition = if def == "undefined" || def.is_empty() {
                None
            } else {
                Some(def)
            };
            // Il genere dalla radice della definizione, con la regola comune
            // dei driver. Fino al 24/10 si cercava `PROJCS[` nel testo, e un
            // `PROJECTEDCRS[...]` usciva geografico, `lon_lat`.

            // GeoPackage memorizza x = easting o longitudine, y = northing o
            // latitudine, qualunque sia il CRS (GPKG 1.3, 2.1.3.1.1): l'ordine
            // si dichiara dal formato, non dal registro (GEO-002).
            crs_evidence::resolve(Some(id), definition, None, DESCRIPTOR.id(), true)
        }
        Err(rusqlite::Error::QueryReturnedNoRows) => {
            let raw = RawCrs::new(format!("GeoPackage srs_id={srs_id}"), None);
            Err(PlenoraIoError::crs_non_risolto_redatto("gpkg", &raw))
        }
        // `definition` e' `NOT NULL` per la specifica: un `NULL` e' la lettura
        // fallita di prima, non un tetto superato.
        Ok((_, _, _, true)) | Err(_) => Err(err(&PublicMessage::Curated(
            "lettura di gpkg_spatial_ref_sys fallita",
        ))),
    }
}

mod affinity;
mod contract_plan;
mod schema;
use schema::{build_schema, schema_read_loss};

/// Header `StandardGeoPackageBinary` estratto dal blob. Il chiamante deve confrontarne `srs_id`
/// con quello del layer prima di esporre la geometria.
struct GpkgBlobHeader<'a> {
    srs_id: i32,
    payload: &'a [u8],
}

fn parse_gpkg_header(blob: &[u8]) -> Result<GpkgBlobHeader<'_>> {
    if blob.len() < 8 || &blob[0..2] != b"GP" {
        return Err(err(&PublicMessage::Curated(
            "blob geometria GeoPackage non valido (magic)",
        )));
    }
    let envelope = match (blob[3] >> 1) & 0x07 {
        0 => 0,
        1 => 32,
        2 | 3 => 48,
        4 => 64,
        _ => {
            return Err(err(&PublicMessage::Curated(
                "envelope GeoPackage non valido",
            )))
        }
    };
    let start = 8 + envelope;
    if blob.len() < start {
        return Err(err(&PublicMessage::Curated(
            "blob geometria GeoPackage troncato",
        )));
    }
    // Byte 3 bit 0 = byte order (0 big endian, 1 little endian) per l'header;
    // per il payload la endianess e' nel primo byte del WKB. Qui interpreta
    // solo il campo srs_id dell'header GeoPackage secondo la stessa flag.
    let little_endian = (blob[3] & 0x01) == 0x01;
    let bytes: [u8; 4] = [blob[4], blob[5], blob[6], blob[7]];
    let srs_id = if little_endian {
        i32::from_le_bytes(bytes)
    } else {
        i32::from_be_bytes(bytes)
    };
    Ok(GpkgBlobHeader {
        srs_id,
        payload: &blob[start..],
    })
}

/// API storica: preserva l'estrazione del solo payload per i chiamanti che
/// non hanno accesso al CRS del layer (per esempio i test o gli helper di
/// utilita' su blob singoli). I reader di produzione usano
/// [`parse_gpkg_header`] e confrontano `srs_id`.
fn strip_gpkg_header(blob: &[u8]) -> Result<&[u8]> {
    parse_gpkg_header(blob).map(|header| header.payload)
}

/// Header `GeoPackage` di otto byte senza envelope per il payload WKB, con flag endianess al bit 0
/// ed empty al bit 4.
const fn gpkg_header(srs_id: i32, is_empty: bool) -> [u8; 8] {
    let s = srs_id.to_le_bytes();
    // Bit 0 = 1 (little-endian). Bit 4 = 1 se il payload rappresenta una
    // geometria vuota, come richiesto dallo standard GeoPackage 1.3
    // (Clause 2.1.3.1.1 GeoPackageBinaryHeader).
    let flags: u8 = if is_empty { 0x11 } else { 0x01 };
    [b'G', b'P', 0, flags, s[0], s[1], s[2], s[3]]
}

/// Classifica il bit empty `GeoPackage` per ISO/EWKB XY/Z/M/ZM, tipi 1–7, scendendo nei figli e
/// riconoscendo POINT EMPTY NaN con i limiti WKB condivisi (coordinate e figli, plausibilità prima
/// dell’addebito).
///
/// Rifiuta payload troncati, ordine o flavor invalidi, membri incompatibili,
/// overflow e quote esaurite; tipi estesi non dimensionabili rendono non vuoto anche il contenitore
/// senza costruire un AST lossless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WkbShape {
    Empty,
    NonEmpty,
}

impl WkbShape {
    const fn is_empty(self) -> bool {
        matches!(self, Self::Empty)
    }
}

fn wkb_shape(payload: &[u8], limiti: &WkbLimits) -> Result<WkbShape> {
    let measured = driver_common::wkb_visit::visit(payload, limiti, DESCRIPTOR.wkb_visit_policy())
        .map_err(|error| error.into_error(err, plenora_io_model::ErrorPhase::Write))?;
    Ok(if measured.empty {
        WkbShape::Empty
    } else {
        WkbShape::NonEmpty
    })
}

/// Gli identificatori la cui riga di `gpkg_spatial_ref_sys` il writer
/// registra sempre, con una definizione canonica.
pub use plenora_io_core::registry::descrittori::gpkg::SRS_CON_DEFINIZIONE_CANONICA;

/// WKT 1 di EPSG:4326 dalla tabella 21 di `GeoPackage` 1.3, requisito 11. Omette AXIS e porta
/// l’autorità di radice che i lettori risolvono come EPSG:4326.
pub const WKT_WGS84_GPKG: &str = "GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563,AUTHORITY[\"EPSG\",\"7030\"]],AUTHORITY[\"EPSG\",\"6326\"]],PRIMEM[\"Greenwich\",0,AUTHORITY[\"EPSG\",\"8901\"]],UNIT[\"degree\",0.0174532925199433,AUTHORITY[\"EPSG\",\"9122\"]],AUTHORITY[\"EPSG\",\"4326\"]]";

fn init_gpkg(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA application_id = 1196444487;
         PRAGMA user_version = 10300;
         CREATE TABLE gpkg_spatial_ref_sys (srs_name TEXT NOT NULL, srs_id INTEGER PRIMARY KEY,
            organization TEXT NOT NULL, organization_coordsys_id INTEGER NOT NULL,
            definition TEXT NOT NULL, description TEXT);
         CREATE TABLE gpkg_contents (table_name TEXT PRIMARY KEY, data_type TEXT NOT NULL,
            identifier TEXT, description TEXT DEFAULT '',
            last_change DATETIME NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
            min_x DOUBLE, min_y DOUBLE, max_x DOUBLE, max_y DOUBLE, srs_id INTEGER);
         CREATE TABLE gpkg_geometry_columns (table_name TEXT NOT NULL, column_name TEXT NOT NULL,
            geometry_type_name TEXT NOT NULL, srs_id INTEGER NOT NULL, z TINYINT NOT NULL,
            m TINYINT NOT NULL, PRIMARY KEY (table_name, column_name));
         INSERT INTO gpkg_spatial_ref_sys VALUES
            ('undefined cartesian', -1, 'NONE', -1, 'undefined', 'undefined'),
            ('undefined geographic', 0, 'NONE', 0, 'undefined', 'undefined');",
    )
    .map_err(sql_err)?;
    // La riga di WGS 84 lega la definizione come parametro: il WKT porta
    // virgolette, e nel testo SQL andrebbe riscritto a mano.
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys VALUES \
         ('WGS 84 geodetic', 4326, 'EPSG', 4326, ?1, 'longitude/latitude')",
        [WKT_WGS84_GPKG],
    )
    .map_err(sql_err)?;
    Ok(())
}

const fn sqlite_type(dt: &DataType) -> &'static str {
    match dt {
        DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Boolean => "INTEGER",
        DataType::Float16 | DataType::Float32 | DataType::Float64 => "REAL",
        DataType::Binary
        | DataType::LargeBinary
        | DataType::BinaryView
        | DataType::FixedSizeBinary(_) => "BLOB",
        _ => "TEXT",
    }
}

/// CRS del layer in scrittura.
struct LayerCrs {
    id: Option<String>,
    /// La definizione da scrivere in `definition`: solo un WKT 1.
    definition: Option<String>,
    /// `plenora.geometry.srid` (GEO-008): quando c'e' e' lo SRID dei valori,
    /// e diventa lo `srs_id` del layer.
    srid: Option<i32>,
}

/// CRS del layer in scrittura: dal contratto (id + WKT + SRID) se presente,
/// altrimenti dall'id e dallo SRID nei metadati del campo geometria.
fn layer_crs(layer: &plenora_io_core::WriteLayer, geom_idx: usize) -> Result<LayerCrs> {
    if let Some(g) = &layer.contract.geometry {
        // La colonna `definition` porta un WKT 1: un PROJJSON o un WKT 2 non
        // ci vanno (la capability ne dichiara la perdita, `verbatim_solo`).
        let definition = g
            .crs
            .definition()
            .filter(|_| {
                g.resolved_crs().and_then(|crs| crs.definition_format)
                    == Some(plenora_io_model::crs::CrsDefinitionFormat::Wkt)
            })
            .map(str::to_owned);
        return Ok(LayerCrs {
            id: g.crs.id().map(str::to_owned),
            definition,
            srid: g.srid,
        });
    }
    let metadata = layer.contract.schema.field(geom_idx).metadata();
    let srid = metadata
        .get(plenora_io_model::geometry::PLENORA_SRID_KEY)
        .map(|testo| {
            // La grammatica dello SRID (`0|-?[1-9][0-9]*`), non `str::parse`,
            // che accetterebbe `+4326` e `04326`.
            plenora_io_model::crs::codice_intero_canonico(testo).ok_or_else(|| {
                PlenoraIoError::crs_redatto(&PublicMessage::Curated(
                    "metadato plenora.geometry.srid non intero nel campo geometria",
                ))
            })
        })
        .transpose()?;
    Ok(LayerCrs {
        id: metadata
            .get(plenora_io_model::geometry::GEO_CRS_KEY)
            .cloned(),
        definition: None,
        srid,
    })
}

/// Risolve il `srs_id` `GeoPackage` per il CRS dato, registrandolo in
/// `gpkg_spatial_ref_sys` se la riga non c'e'. Senza WKT reale usa
/// `definition='undefined'`: GDAL risolve comunque il CRS da organization+code.
///
/// Lo `srs_id` e' `plenora.geometry.srid` quando il campo lo dichiara,
/// altrimenti il codice dell'autorita' (la mappatura documentata di GEO-008).
/// Una riga gia' presente con quello `srs_id` si riusa solo se descrive la
/// stessa organizzazione e lo stesso codice: altrimenti la geometria finirebbe
/// legata a un CRS che non e' il suo, e il conflitto si rifiuta.
fn register_srs(conn: &Connection, crs: &LayerCrs) -> Result<i32> {
    // Un CRS senza identificatore, o con un codice che non e' un intero
    // canonico, e' un ingresso conforme che `gpkg_spatial_ref_sys` non
    // rappresenta: la riga vuole un'organizzazione e un codice intero. E' un
    // limite del bersaglio, `unsupported` (REJ-001 «support»); fino alla
    // rilettura 11 era `crs`, e un `OGC:CRS84` letto da un GeoJSON usciva «non
    // risolto».
    let Some(id) = crs.id.as_deref() else {
        return Err(PlenoraIoError::non_supportato_redatto(
            &PublicMessage::Curated(
                "GeoPackage registra un CRS per organizzazione e codice, e il CRS non ha un \
             identificatore",
            ),
        ));
    };
    // GEO-020: il codice di un catalogo locale identifica un CRS solo
    // nell'installazione che l'ha scritto. Il GeoPackage e' un'altra
    // installazione, e il lettore rifiuterebbe la riga con categoria `crs`.
    if plenora_io_model::crs_definizione::autorita_locale(id) {
        return Err(PlenoraIoError::crs_redatto(&PublicMessage::Curated(
            "CRS di un catalogo locale (GEO-020): il codice non identifica il CRS \
             fuori dall'installazione d'origine",
        )));
    }
    // Il codice si porta nell'intero di `organization_coordsys_id` solo se e'
    // canonico: `EPSG:04326` o `EPSG:+4326` diventerebbero 4326 e si
    // rileggerebbero `EPSG:4326`, un'altra identita' (GEO-005 confronta i
    // codici come testo). Un codice cosi' non e' rappresentabile, e si rifiuta.
    let native_id = if id == "OGC:CRS84" { "EPSG:4326" } else { id };
    let Some((auth, code_i)) = native_id.split_once(':').and_then(|(auth, code)| {
        Some((
            auth.to_ascii_uppercase(),
            plenora_io_model::crs::codice_intero_canonico(code)?,
        ))
    }) else {
        return Err(PlenoraIoError::non_supportato_redatto(
            &PublicMessage::Curated(
                "GeoPackage registra un CRS con un codice intero dell'organizzazione, e \
             l'identificatore del CRS non ne ha uno canonico",
            ),
        ));
    };
    // Motivo fallback: In assenza di SRID usa il codice numerico gia ricavato dall autorita CRS.
    let srs_id = crs.srid.unwrap_or(code_i);
    let esistente: Option<(String, i64)> = conn
        .query_row(
            "SELECT organization, organization_coordsys_id FROM gpkg_spatial_ref_sys \
             WHERE srs_id = ?1",
            [srs_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(sql_err)?;
    match esistente {
        Some((org, code)) if org.eq_ignore_ascii_case(&auth) && code == i64::from(code_i) => {}
        Some(_) => {
            return Err(PlenoraIoError::crs_redatto(&PublicMessage::Curated(
                "srs_id GeoPackage gia' assegnato a un altro CRS in gpkg_spatial_ref_sys",
            )));
        }
        None => {
            conn.execute(
                "INSERT INTO gpkg_spatial_ref_sys \
                 (srs_name, srs_id, organization, organization_coordsys_id, definition, description) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id,
                    srs_id,
                    auth,
                    code_i,
                    // Motivo fallback: Definizione CRS assente: usa il marcatore previsto da GeoPackage.
                    crs.definition.as_deref().unwrap_or("undefined"),
                    "importato da plenora-io"
                ],
            )
            .map_err(sql_err)?;
        }
    }
    Ok(srs_id)
}

fn create_feature_table(
    conn: &Connection,
    name: &str,
    schema: &Schema,
    srs_id: i32,
    geometry_contract: Option<&GeometryColumnContract>,
    properties: Option<&plenora_io_core::property_plan::PropertyPlan>,
    geom_idx: Option<usize>,
) -> Result<ActiveLayer> {
    let properties = properties
        .cloned()
        // Motivo fallback: Senza piano fornito costruisce il piano dallo schema corrente.
        .unwrap_or_else(|| plenora_io_core::property_plan::PropertyPlan::new(schema, "gpkg", None));
    let projected = plenora_io_core::property_plan::gpkg_write_schema(schema);
    let schema = &projected;
    let geom_name = geom_idx.map(|i| schema.field(i).name().clone());

    let identity = contract_plan::ContractPlan::from_schema(schema)?;
    let cols_ddl = schema::columns_ddl(schema, geom_idx);
    conn.execute(
        &format!(
            "CREATE TABLE \"{}\" ({})",
            name.replace('"', "\"\""),
            cols_ddl.join(", ")
        ),
        [],
    )
    .map_err(sql_err)?;
    // Finding #12 review 2026-08-15: `gpkg_contents.last_change` e' nullable
    // ma la specifica GeoPackage lo richiede come `%Y-%m-%dT%H:%M:%fZ`
    // (ISO 8601 UTC). Compilarlo alla CREATE evita che i validator conformi
    // rifiutino il file per un metadato omesso.
    conn.execute(
        "INSERT INTO gpkg_contents (table_name, data_type, identifier, description, last_change, srs_id) \
         VALUES (?1, ?5, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2)",
        rusqlite::params![name, geom_idx.map(|_| srs_id), schema.metadata().get("gpkg.identifier"), schema.metadata().get("gpkg.description"), if geom_idx.is_some() { "features" } else { "attributes" }],
    )
    .map_err(sql_err)?;
    if let Some(geom_name) = &geom_name {
        let geometry_type = geometry_contract
            .and_then(|contract| match contract.geometry_types.as_slice() {
                [only] => Some(only),
                _ => None,
            })
            .map_or_else(
                || "GEOMETRY".to_owned(),
                |geometry_type| format!("{geometry_type:?}").to_ascii_uppercase(),
            );
        let dimensions = geometry_contract.map_or(CoordinateDimensions::Unknown, |contract| {
            contract.dimensions
        });
        let (z, m) = match dimensions {
            CoordinateDimensions::Xy => (0, 0),
            CoordinateDimensions::Xyz => (1, 0),
            CoordinateDimensions::Xym => (0, 1),
            CoordinateDimensions::Xyzm => (1, 1),
            CoordinateDimensions::Unknown => (2, 2),
        };
        conn.execute(
            "INSERT INTO gpkg_geometry_columns VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![name, geom_name, geometry_type, srs_id, z, m],
        )
        .map_err(sql_err)?;
    }
    identity.with_properties(properties)?.persist(conn, name)?;
    let mut col_list: Vec<String> = geom_name
        .iter()
        .map(|name| format!("\"{}\"", name.replace('"', "\"\"")))
        .collect();
    for (i, f) in schema.fields().iter().enumerate() {
        if Some(i) != geom_idx {
            col_list.push(format!("\"{}\"", f.name().replace('"', "\"\"")));
        }
    }
    let placeholders: Vec<String> = (1..=col_list.len()).map(|i| format!("?{i}")).collect();
    let insert_sql = format!(
        "INSERT INTO \"{}\" ({}) VALUES ({})",
        name.replace('"', "\"\""),
        col_list.join(", "),
        placeholders.join(", ")
    );
    Ok(ActiveLayer {
        geom_idx,
        insert_sql,
        srs_id,
    })
}

/// Entry point non stabile per libFuzzer: esercita l'header binario
/// `GeoPackageBinaryHeader` (magic, flag envelope, dimensionamento) e la
/// decodifica del WKB che lo segue, senza I/O su filesystem. Il payload
/// estratto e' esattamente quello che il reader mette in colonna geometria,
/// quindi un solo input copre entrambi i confini.
///
/// Ritorna l'offset del payload dentro il blob: e' il dato su cui il target
/// verifica che il salto dell'envelope resti quello dichiarato dai flag.
#[doc(hidden)]
pub fn __fuzz_gpkg_geometry(bytes: &[u8]) -> Result<usize> {
    let payload = strip_gpkg_header(bytes)?;
    // Motivo default WKB: Ingresso del fuzzer con input gia limitato dall harness; nessun dataset o quota utente.
    let limiti = WkbLimits::default();
    // La classificazione **prima** del decoder lossless, e l'esito scartato di
    // proposito. Farla seguire le avrebbe fatto vedere solo gli input che il
    // decoder accetta -- cioe' nessuno dei casi che i suoi budget governano:
    // figli troncati, tipi che non sa dimensionare, annidamento oltre il
    // tetto. Qui non si asserisce niente su di essa: cio' che il target
    // sorveglia e' che non panichi e che l'aritmetica resti dentro il tipo,
    // sotto AddressSanitizer.
    let _ = wkb_shape(payload, &limiti);
    decode_wkb(payload, &limiti)?;
    Ok(bytes.len() - payload.len())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
static APERTURE: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

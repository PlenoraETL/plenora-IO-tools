//! Il registro concreto vive qui: i driver dipendono dal core, mai viceversa.
use plenora_io_core::driver::FormatDriver;
use std::path::Path;

type Costruttore = fn() -> Box<dyn FormatDriver>;
const DRIVER: &[Costruttore] = &[
    || Box::new(driver_geoparquet::GeoParquetDriver),
    || Box::new(driver_geojson::GeoJsonDriver),
    || Box::new(driver_csv::CsvDriver),
    || Box::new(driver_gpkg::GpkgDriver),
    || Box::new(driver_shp::ShpDriver),
    || Box::new(driver_kml::KmlDriver),
    || Box::new(driver_xls::XlsDriver),
    || Box::new(driver_dxf::DxfDriver),
    || Box::new(driver_filegdb::FileGdbDriver),
    || Box::new(driver_ipc::IpcDriver),
];

/// Registro predefinito consultabile tramite le API del registro core.
pub struct DriverRegistry(plenora_io_core::DriverRegistry);

impl DriverRegistry {
    #[must_use]
    pub fn predefinito() -> Self {
        let mut registry = plenora_io_core::DriverRegistry::new();
        for costruisci in DRIVER {
            registry.register(costruisci());
        }
        Self(registry)
    }

    /// Selezione per nome, senza accesso al filesystem. BIFF `.xls` resta
    /// non supportato; `.shp.d` e le due serializzazioni IPC conservano gli alias.
    #[must_use]
    pub fn driver_for_path(path: &Path) -> Option<Box<dyn FormatDriver>> {
        let suffisso = if path
            .file_name()
            .and_then(|nome| nome.to_str())
            .is_some_and(|nome| nome.to_ascii_lowercase().ends_with(".shp.d"))
        {
            "shp.d".to_owned()
        } else {
            path.extension()?.to_str()?.to_ascii_lowercase()
        };
        DRIVER.iter().map(|costruisci| costruisci()).find(|driver| {
            driver
                .descriptor()
                .recognised_suffixes()
                .contains(&suffisso.as_str())
        })
    }

    #[must_use]
    pub fn into_inner(self) -> plenora_io_core::DriverRegistry {
        self.0
    }
}

impl std::ops::Deref for DriverRegistry {
    type Target = plenora_io_core::DriverRegistry;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

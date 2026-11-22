//! Le prove di [`super`], in un file loro.
//!
//! Restano un **modulo figlio**: vedono i privati del genitore
//! esattamente come quando stavano dentro di lui, e non allargano di
//! una riga la superficie pubblica del crate.

use super::*;

/// Opzioni di lettura sul modello unificato.
///
/// Da S4.d il percorso di lettura vive interamente li': la memoria dei
/// batch e' una `InternalMemoryLease`, che esiste solo dentro un
/// `PipelineContext`. `opzioni_lettura()` costruisce ancora il ramo
/// legacy — sparira' in S4.e — e con quello `open` fallisce chiuso.
/// Opzioni di scrittura sul modello unificato.
///
/// `opzioni_scrittura()` non esiste piu' (S4.e): le opzioni portano un
/// `OperationBudget`, che nasce da una costruzione che puo' fallire.
// Il helper serve solo ai test che girano con `gdal-backend`:
// senza la feature non lo chiama nessuno, e clippy ha ragione.
#[cfg(feature = "gdal-backend")]
fn opzioni_scrittura() -> WriteOptions {
    match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => WriteOptions::from_write_parts(bundle.into_write_parts()),
        Err(error) => unreachable!("bundle di test non costruibile: {error:?}"),
    }
}

fn opzioni_lettura() -> ReadOptions {
    match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => ReadOptions::from_read_parts(bundle.into_read_parts()),
        Err(error) => unreachable!("bundle di test non costruibile: {error:?}"),
    }
}

/// Il gemello in scrittura di `open_without_gdal_feature_is_typed`.
///
/// Senza `gdal-backend` anche `create` deve fallire **tipizzato**, non
/// panicare ne' restituire un errore generico: il chiamante deve poter
/// distinguere «formato non disponibile in questo build» da «piano non
/// valido», e le due cose hanno rimedi diversi.
///
/// Il piano dev'essere **valido**: `create` esegue `validate_write` prima
/// del ramo stub, quindi un piano scorretto fallirebbe nella validazione e
/// il test proverebbe un'altra cosa.
///
/// Aggiunto dopo la diagnostica differenziale del checkpoint su `8e64965`,
/// che ha trovato questo ramo mai eseguito.
#[cfg(not(feature = "gdal-backend"))]
#[test]
fn create_without_gdal_feature_is_typed() {
    use driver_common::geometry_field;
    use plenora_io_core::{WriteLayer, WritePlan};
    use plenora_io_model::contract::{FieldId, GeometryColumnContract, GeometryType};
    use plenora_io_model::crs::{CrsKind, ResolvedCrs};

    let crs = ResolvedCrs::new(Some("EPSG:3857".to_owned()), CrsKind::Projected, None);
    let schema: std::sync::Arc<arrow_schema::Schema> = std::sync::Arc::new(
        arrow_schema::Schema::new(vec![geometry_field("geometry", "EPSG:3857")]),
    );
    let mut geometria = GeometryColumnContract::wkb_xy(FieldId(0), "geometry", crs, true);
    geometria.set_exact_geometry_types(vec![GeometryType::Point]);
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "points".to_owned(),
            contract: crate::test_contract::declared(&schema, geometria),
        }],
    };

    let opzioni = match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => WriteOptions::from_write_parts(bundle.into_write_parts()),
        Err(errore) => unreachable!("bundle di test non costruibile: {errore:?}"),
    };

    let errore = FileGdbDriver
        .create(Sink::Path("x.gdb".into()), &plan, &opzioni)
        .map(|_| ())
        .expect_err("senza il tier GDB la scrittura non puo' riuscire");

    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Unsupported);
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::Unsupported
    );
    assert!(
        errore.message.contains("--features gdal-backend"),
        "il messaggio deve dire come rimediare: {}",
        errore.message
    );
}

#[test]
fn open_without_gdal_feature_is_typed() {
    // Il percorso esiste: si verifica il backend, non un file mancante.
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../plenora-io-tools/tests/fixtures/canoniche/canonico.gdb");
    let e = FileGdbDriver
        .open(Source::Path(directory), opzioni_lettura())
        .map(|_| ())
        .unwrap_err();
    assert!(matches!(
        e,
        error if error.code == plenora_io_model::IoErrorCode::Unsupported
    ));
}

/// Un layer con due campi geometrici non si legge: il reader prendeva il primo
/// e gli altri sparivano dallo schema (GEO-012). Zero e uno restano leggibili:
/// una tabella non ne ha, una feature class ne ha uno.
#[test]
fn piu_campi_geometrici_rendono_il_layer_non_supportato() {
    assert!(rifiuta_piu_geometrie(0).is_ok());
    assert!(rifiuta_piu_geometrie(1).is_ok());
    let errore = rifiuta_piu_geometrie(2).unwrap_err();
    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Unsupported);
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::Unsupported
    );
}

#[test]
fn curve_opzioni_e_precedenza() {
    assert_eq!(
        curve_di_lettura(&opzioni_lettura()).unwrap(),
        Curve::Conserva
    );
    let opts = opzioni_lettura().with_curve(Curve::Rifiuta);
    assert_eq!(curve_di_lettura(&opts).unwrap(), Curve::Rifiuta);
    let mut opts = opts.with_format_options(std::collections::BTreeMap::from([(
        "curve".into(),
        "linearizza".into(),
    )]));
    assert_eq!(
        curve_di_lettura(&opts).unwrap(),
        Curve::Linearizza { passo_gradi: 4.0 }
    );
    opts.format_options
        .insert("curve.passo_gradi".into(), "2".into());
    assert_eq!(
        curve_di_lettura(&opts).unwrap(),
        Curve::Linearizza { passo_gradi: 2.0 }
    );
    opts.format_options.insert("curve".into(), "rifiuta".into());
    assert_eq!(curve_di_lettura(&opts).unwrap(), Curve::Rifiuta);
}

#[test]
fn curve_rifiuta_passi_invalidi() {
    for value in ["0", "-1", "NaN", "inf", "-inf", "", "abc"] {
        let opts = opzioni_lettura().with_format_options(std::collections::BTreeMap::from([(
            "curve.passo_gradi".into(),
            value.into(),
        )]));
        assert!(curve_di_lettura(&opts).is_err(), "{value}");
    }
    for passo_gradi in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(
            curve_di_lettura(&opzioni_lettura().with_curve(Curve::Linearizza { passo_gradi }))
                .is_err()
        );
    }
    let opts = opzioni_lettura().with_format_options(std::collections::BTreeMap::from([(
        "curve".into(),
        "ignora".into(),
    )]));
    assert!(curve_di_lettura(&opts).is_err());
}

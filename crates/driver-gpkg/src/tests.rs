//! Le prove di [`super`], in un file loro.
//!
//! Restano un **modulo figlio**: vedono i privati del genitore
//! esattamente come quando stavano dentro di lui, e non allargano di
//! una riga la superficie pubblica del crate.

use super::*;
use plenora_io_model::crs::CrsKind;

/// `classe_sqlite` traduce ogni errore che sappiamo costruire.
///
/// Ventisette percorsi passano da `sql_err`, e la classe e' cio' che
/// distingue le loro cause dopo che il testo di `rusqlite` ha smesso di
/// uscire. La misura di copertura differenziale del checkpoint su
/// `effc4ab` ha trovato questo `match` **mai attraversato**: ventidue righe
/// cambiate e mai eseguite.
///
/// Non tutte le varianti di `rusqlite::Error` sono costruibili da fuori —
/// alcune portano tipi opachi del motore. Quelle che lo sono vengono
/// provate tutte; il ramo di riserva copre il resto per costruzione.
#[test]
fn la_classe_sqlite_traduce_ogni_variante_costruibile() {
    use rusqlite::Error as E;

    let campioni: Vec<(E, &str)> = vec![
        (E::SqliteSingleThreadedMode, "modalita' single-threaded"),
        (E::ExecuteReturnedResults, "execute ha restituito righe"),
        (E::QueryReturnedNoRows, "nessuna riga"),
        (E::InvalidColumnIndex(3), "indice di colonna non valido"),
        (
            E::InvalidColumnName("mancante".to_owned()),
            "nome di colonna non valido",
        ),
        (
            E::StatementChangedRows(2),
            "numero di righe modificate inatteso",
        ),
        (E::InvalidQuery, "query non valida"),
        (E::MultipleStatement, "piu' istruzioni in una sola"),
        (
            E::InvalidParameterCount(1, 2),
            "numero di parametri non valido",
        ),
        (
            E::InvalidParameterName(":assente".to_owned()),
            "nome di parametro non valido",
        ),
    ];

    let mut visti = std::collections::BTreeSet::new();
    for (errore, atteso) in &campioni {
        assert_eq!(classe_sqlite(errore), *atteso);
        visti.insert(*atteso);
    }
    assert_eq!(
        visti.len(),
        campioni.len(),
        "due varianti distinte non devono avere la stessa classe"
    );

    // La classe finisce nel messaggio, e il testo della dipendenza no.
    let errore = sql_err(E::QueryReturnedNoRows);
    assert_eq!(errore.driver.as_deref(), Some("gpkg"));
    assert!(errore.message.contains("nessuna riga"));
    assert!(
        !errore.message.contains("Query returned no rows"),
        "il Display di rusqlite non deve uscire: {}",
        errore.message
    );
}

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

use plenora_io_core::request::{BatchTarget, ProjectionMode, ReadScope};
use plenora_io_core::WriteLayer;
use plenora_io_model::wkb::{encode_wkb, to_wkb, WkbCoordinate, WkbFlavor, WkbGeometry, WkbValue};
use plenora_io_model::CancellationToken;

/// Legge tutti i batch e restituisce il report di perdita accumulato.
fn read_all_and_loss(dataset: &dyn OpenDatasetHandle) -> LossReport {
    let mut reader = dataset
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    while reader.next_batch().unwrap().is_some() {}
    reader.loss_report()
}

/// Scrive un gpkg con una colonna dichiarata INTEGER, poi vi inserisce
/// valori REAL con SQL diretto. `SQLite` ha affinita', non vincoli: un REAL
/// non convertibile senza perdita resta REAL anche in colonna INTEGER, ed
/// e' esattamente il caso che un file legittimo puo' produrre.
#[test]
fn real_values_in_an_integer_column_are_reported_as_loss_not_silently_coerced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("coercion.gpkg");
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let geometry = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(0.0, 0.0))).unwrap();
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![Some(geometry.as_slice())])),
            Arc::new(Int64Array::from(vec![1])),
        ],
    )
    .unwrap();
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "features".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let driver = GpkgDriver;
    let mut writer = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();

    let conn = Connection::open(&path).unwrap();
    // 7.0 viene convertito a INTEGER dall'affinita' (conversione lossless):
    // nessuna perdita. 1.5 e 1e300 restano REAL.
    conn.execute_batch(
        "UPDATE features SET id = 1.5 WHERE fid = 1;
             INSERT INTO features (fid, geom, id) SELECT 2, geom, 1e300 FROM features WHERE fid = 1;
             INSERT INTO features (fid, geom, id) SELECT 3, geom, 7.0 FROM features WHERE fid = 1;",
    )
    .unwrap();
    // Precondizione del test: l'affinita' si e' comportata come previsto.
    let kinds: Vec<String> = conn
        .prepare("SELECT typeof(id) FROM features ORDER BY fid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(std::result::Result::unwrap)
        .collect();
    assert_eq!(kinds, vec!["real", "real", "integer"]);
    drop(conn);

    let dataset = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    let loss = read_all_and_loss(dataset.as_ref());

    assert_eq!(loss.counts.get(INTEGER_COLUMN_REAL_TRUNCATED), Some(&1));
    assert_eq!(loss.counts.get(INTEGER_COLUMN_REAL_SATURATED), Some(&1));
    // Il 7.0 convertito dall'affinita' non e' una perdita.
    assert_eq!(loss.counts.values().sum::<u64>(), 2);
    assert!(!loss.counts.contains_key(SCHEMA_NORMALIZED));
    // Un esempio per coppia (campo, categoria), mai uno per riga.
    assert_eq!(loss.esempi_trattenuti(), 2);
    // Il nome della colonna non c'e' piu': al suo posto l'indice nello
    // schema, e i due esempi restano distinti per quello.
    assert!(loss.esempi_canonici().all(|example| {
        !example.context.contains("field=")
            && (example.posizione.field_index.is_some()
                || example.category == SCHEMA_NORMALIZED
                || example.category == "native_layer_metadata_not_preserved")
    }));
}

/// Le due guardie difensive non sono raggiungibili da un file: `SQLite`
/// memorizza NaN come NULL e l'affinita' REAL converte gli interi in
/// virgola mobile prima che il driver li veda. Restano perche' rendono
/// esplicita un'invariante che oggi dipende dalle regole di affinita', e
/// si verificano al livello in cui sono scritte.
#[test]
fn non_finite_and_wide_integers_are_declared_never_silently_substituted() {
    let mut integer_column = ColBuilder::new(&DataType::Int64);
    assert_eq!(
        integer_column.append(ValueRef::Real(f64::NAN)),
        Some(Coercion::NonFiniteDiscarded)
    );
    assert_eq!(
        integer_column.append(ValueRef::Real(f64::INFINITY)),
        Some(Coercion::NonFiniteDiscarded)
    );
    // Un NaN non diventa mai lo zero plausibile e falso di `as i64`.
    let values = integer_column.finish();
    assert_eq!(values.null_count(), 2);

    let mut real_column = ColBuilder::new(&DataType::Float64);
    assert_eq!(
        real_column.append(ValueRef::Integer(9_007_199_254_740_993)),
        Some(Coercion::IntegerPrecisionUnverifiable)
    );
    assert_eq!(real_column.append(ValueRef::Integer(7)), None);
}

/// I valori gia' rappresentabili non producono perdita: il gate non deve
/// diventare rumoroso su file corretti.
#[test]
fn representable_values_produce_no_loss() {
    let mut integer_column = ColBuilder::new(&DataType::Int64);
    assert_eq!(integer_column.append(ValueRef::Integer(42)), None);
    // REAL senza parte frazionaria e dentro l'intervallo: esatto.
    assert_eq!(integer_column.append(ValueRef::Real(7.0)), None);
    assert_eq!(integer_column.append(ValueRef::Real(-7.0)), None);
    // Il limite negativo e' rappresentabile, quello positivo no.
    assert_eq!(
        integer_column.append(ValueRef::Real(-SATURATION_BOUND)),
        None
    );
    assert_eq!(
        integer_column.append(ValueRef::Real(SATURATION_BOUND)),
        Some(Coercion::RealSaturated)
    );
}

#[test]
fn fuzz_entrypoint_reports_the_envelope_offset_declared_by_the_flags() {
    let payload = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(1.0, 2.0))).unwrap();

    let mut senza_envelope = gpkg_header(4326, false).to_vec();
    senza_envelope.extend_from_slice(&payload);
    assert_eq!(__fuzz_gpkg_geometry(&senza_envelope).unwrap(), 8);

    // Envelope XY dichiarato nei flag: 32 byte fra header e payload.
    let mut con_envelope = gpkg_header(4326, false).to_vec();
    con_envelope[3] |= 0x02;
    con_envelope.extend_from_slice(&[0_u8; 32]);
    con_envelope.extend_from_slice(&payload);
    assert_eq!(__fuzz_gpkg_geometry(&con_envelope).unwrap(), 40);

    // Magic assente e blob troncato restano rifiuti, non panic.
    assert!(__fuzz_gpkg_geometry(b"XX\x00\x01\x00\x00\x00\x00").is_err());
    assert!(__fuzz_gpkg_geometry(&senza_envelope[..7]).is_err());
}

/// La forma con la quota predefinita.
///
/// Le sonde della forma non variano i tetti: ripetere `WkbLimits::default()`
/// su ogni riga direbbe che li stanno provando, e a provarli sono le due
/// sonde dei budget, che partono dai loro campi.
fn forma(payload: &[u8]) -> Result<WkbShape> {
    wkb_shape(payload, &WkbLimits::default())
}

// Helper solo per test: header WKB `little-endian` per un tipo dato.
fn wkb_le_header(geometry_type: u32) -> Vec<u8> {
    let mut buffer = vec![0x01_u8];
    buffer.extend_from_slice(&geometry_type.to_le_bytes());
    buffer
}

/// `POINT (x y)` little-endian.
fn punto(x: f64, y: f64) -> Vec<u8> {
    let mut buffer = wkb_le_header(1);
    buffer.extend_from_slice(&x.to_le_bytes());
    buffer.extend_from_slice(&y.to_le_bytes());
    buffer
}

/// `POINT EMPTY`, cioe' `POINT (NaN NaN)`.
fn punto_vuoto() -> Vec<u8> {
    punto(f64::NAN, f64::NAN)
}

/// Una collezione del tipo dato, con i figli gia' serializzati.
fn collezione(tipo: u32, figli: &[Vec<u8>]) -> Vec<u8> {
    let mut buffer = wkb_le_header(tipo);
    let quanti = u32::try_from(figli.len()).expect("figli oltre u32 in una fixture");
    buffer.extend_from_slice(&quanti.to_le_bytes());
    for figlio in figli {
        buffer.extend_from_slice(figlio);
    }
    buffer
}

/// `POINT (x y)` **big-endian**: stesso significato, byte al contrario.
///
/// Il byte order lo sceglie chi scrive, ed e' il primo byte del payload:
/// un lettore che sapesse leggere solo una delle due forme rifiuterebbe
/// meta' dei file legittimi -- o peggio, ne leggerebbe i conteggi al
/// contrario.
fn punto_be(x: f64, y: f64) -> Vec<u8> {
    let mut buffer = vec![0x00_u8];
    buffer.extend_from_slice(&1_u32.to_be_bytes());
    buffer.extend_from_slice(&x.to_be_bytes());
    buffer.extend_from_slice(&y.to_be_bytes());
    buffer
}

/// Una collezione big-endian con i figli gia' serializzati.
fn collezione_be(tipo: u32, figli: &[Vec<u8>]) -> Vec<u8> {
    let mut buffer = vec![0x00_u8];
    buffer.extend_from_slice(&tipo.to_be_bytes());
    let quanti = u32::try_from(figli.len()).expect("figli oltre u32 in una fixture");
    buffer.extend_from_slice(&quanti.to_be_bytes());
    for figlio in figli {
        buffer.extend_from_slice(figlio);
    }
    buffer
}

/// Una `LineString` XY con i punti indicati, coordinate a zero.
fn sequenza(punti: usize) -> Vec<u8> {
    let mut buffer = wkb_le_header(2);
    let quanti = u32::try_from(punti).expect("punti oltre u32 in una fixture");
    buffer.extend_from_slice(&quanti.to_le_bytes());
    buffer.extend_from_slice(&vec![0_u8; punti * 16]);
    buffer
}

/// Un poligono XY con gli anelli dichiarati, ciascuno con i punti indicati.
///
/// Le coordinate sono zeri: la forma di un poligono dipende dal **numero**
/// di punti, non dal loro valore, e uno zero non e' `NaN`.
fn poligono(anelli: &[usize]) -> Vec<u8> {
    let mut buffer = wkb_le_header(3);
    let quanti = u32::try_from(anelli.len()).expect("anelli oltre u32 in una fixture");
    buffer.extend_from_slice(&quanti.to_le_bytes());
    for punti in anelli {
        let quanti = u32::try_from(*punti).expect("punti oltre u32 in una fixture");
        buffer.extend_from_slice(&quanti.to_le_bytes());
        buffer.extend_from_slice(&vec![0_u8; punti * 16]);
    }
    buffer
}

#[test]
fn wkb_shape_riconosce_point_empty_come_nan_nan() {
    // Finding #12 follow-up review 2026-08-15: POINT EMPTY viene
    // codificato con coordinate tutte NaN. Il flag "empty" del header
    // GeoPackage deve rispecchiare questa condizione, altrimenti i
    // validator conformi rifiutano il file.
    let mut payload = wkb_le_header(1); // ISO WKB Point XY
    payload.extend_from_slice(&f64::NAN.to_le_bytes());
    payload.extend_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(forma(&payload).unwrap(), WkbShape::Empty);

    // Un Point con coordinate finite deve restare non-empty.
    let mut concreto = wkb_le_header(1);
    concreto.extend_from_slice(&1.5_f64.to_le_bytes());
    concreto.extend_from_slice(&2.5_f64.to_le_bytes());
    assert_eq!(forma(&concreto).unwrap(), WkbShape::NonEmpty);
}

#[test]
fn wkb_shape_riconosce_point_empty_anche_in_xyz_e_xyzm() {
    // POINT Z EMPTY: type = 1001, 3 doubles NaN.
    let mut xyz = wkb_le_header(1001);
    for _ in 0..3 {
        xyz.extend_from_slice(&f64::NAN.to_le_bytes());
    }
    assert_eq!(forma(&xyz).unwrap(), WkbShape::Empty);

    // POINT ZM EMPTY: type = 3001, 4 doubles NaN.
    let mut xyzm = wkb_le_header(3001);
    for _ in 0..4 {
        xyzm.extend_from_slice(&f64::NAN.to_le_bytes());
    }
    assert_eq!(forma(&xyzm).unwrap(), WkbShape::Empty);

    // Point Z con Z finita e X/Y NaN NON e' empty (basta una
    // coordinata finita per contare come non-empty).
    let mut mixed = wkb_le_header(1001);
    mixed.extend_from_slice(&f64::NAN.to_le_bytes());
    mixed.extend_from_slice(&f64::NAN.to_le_bytes());
    mixed.extend_from_slice(&42.0_f64.to_le_bytes());
    assert_eq!(forma(&mixed).unwrap(), WkbShape::NonEmpty);
}

#[test]
fn wkb_shape_supporta_ewkb_con_srid() {
    // EWKB Point con SRID (flag 0x2000_0000 | tipo 1): dopo il type
    // c'e' l'SRID (4 byte) e poi le coordinate. Un POINT (1,2) SRID=4326
    // deve risultare non-empty.
    let mut payload = vec![0x01_u8];
    let type_flags: u32 = 0x2000_0000 | 1;
    payload.extend_from_slice(&type_flags.to_le_bytes());
    payload.extend_from_slice(&4326_u32.to_le_bytes()); // SRID
    payload.extend_from_slice(&1.0_f64.to_le_bytes());
    payload.extend_from_slice(&2.0_f64.to_le_bytes());
    assert_eq!(forma(&payload).unwrap(), WkbShape::NonEmpty);

    // Stesso layout con NaN,NaN e' Point EMPTY.
    let mut empty = vec![0x01_u8];
    empty.extend_from_slice(&type_flags.to_le_bytes());
    empty.extend_from_slice(&4326_u32.to_le_bytes());
    empty.extend_from_slice(&f64::NAN.to_le_bytes());
    empty.extend_from_slice(&f64::NAN.to_le_bytes());
    assert_eq!(forma(&empty).unwrap(), WkbShape::Empty);

    // MULTIPOINT EMPTY EWKB con SRID: type 4 + SRID flag, poi
    // 4 byte SRID e 4 byte count=0.
    let mut multi_empty = vec![0x01_u8];
    let multi_type: u32 = 0x2000_0000 | 4;
    multi_empty.extend_from_slice(&multi_type.to_le_bytes());
    multi_empty.extend_from_slice(&4326_u32.to_le_bytes());
    multi_empty.extend_from_slice(&0_u32.to_le_bytes());
    assert_eq!(forma(&multi_empty).unwrap(), WkbShape::Empty);
}

#[test]
fn wkb_shape_fallisce_chiuso_sui_payload_ambigui() {
    // Header troncato: 5 byte minimi non presenti.
    assert!(forma(&[0x01, 0x01]).is_err());
    // Byte-order invalido.
    assert!(forma(&[0x02, 0x00, 0x00, 0x00, 0x01]).is_err());
    // Point ISO con coordinate mancanti (solo header, niente doubles).
    assert!(forma(&wkb_le_header(1)).is_err());
    // LineString ISO senza il conteggio.
    assert!(forma(&wkb_le_header(2)).is_err());
    // Flavor ISO invalido (type = 4123 → flavor 4 sconosciuto).
    assert!(forma(&wkb_le_header(4123)).is_err());
    // EWKB con SRID ma payload che finisce prima dell'SRID.
    let mut ewkb_troncato = vec![0x01_u8];
    let type_flags: u32 = 0x2000_0000 | 1;
    ewkb_troncato.extend_from_slice(&type_flags.to_le_bytes());
    // niente 4 byte SRID: il payload finisce qui
    assert!(forma(&ewkb_troncato).is_err());
}

/// Gli stessi rifiuti, un livello piu' sotto.
///
/// Prima di S11 nessuno di questi payload veniva guardato oltre il
/// conteggio: erano tutti «non vuoti» e passavano.
#[test]
fn wkb_shape_fallisce_chiuso_sui_figli_malformati() {
    // Un figlio troncato a meta' delle coordinate.
    let intero = collezione(7, &[punto(1.0, 2.0)]);
    assert!(forma(&intero[..intero.len() - 1]).is_err());

    // Un figlio con byte order invalido.
    let mut cattivo = punto(1.0, 2.0);
    cattivo[0] = 0x02;
    assert!(forma(&collezione(7, &[cattivo])).is_err());

    // Un anello che dichiara piu' punti di quanti il payload ne porti.
    let mut bugiardo = wkb_le_header(3);
    bugiardo.extend_from_slice(&1_u32.to_le_bytes());
    bugiardo.extend_from_slice(&1000_u32.to_le_bytes());
    assert!(forma(&bugiardo).is_err());

    // Un conteggio di punti che, moltiplicato per la coordinata, esce dal
    // payload di parecchi ordini di grandezza: nessun overflow, un
    // rifiuto.
    let mut enorme = wkb_le_header(2);
    enorme.extend_from_slice(&u32::MAX.to_le_bytes());
    assert!(forma(&enorme).is_err());

    // Una collezione che dichiara piu' figli di quanti ne contenga: il
    // secondo manca.
    let mut incompleta = wkb_le_header(7);
    incompleta.extend_from_slice(&2_u32.to_le_bytes());
    incompleta.extend_from_slice(&punto(1.0, 2.0));
    assert!(forma(&incompleta).is_err());
}

#[test]
fn wkb_shape_rileva_le_collezioni_vuote() {
    // MULTIPOINT EMPTY (ISO): type 4, count 0.
    let mut mp = wkb_le_header(4);
    mp.extend_from_slice(&0_u32.to_le_bytes());
    assert_eq!(forma(&mp).unwrap(), WkbShape::Empty);

    // MULTIPOINT con un punto vero: non-empty.
    assert_eq!(
        forma(&collezione(4, &[punto(1.0, 2.0)])).unwrap(),
        WkbShape::NonEmpty
    );

    // Un conteggio che dichiara un figlio assente **non** e' piu' un
    // non-empty per costruzione: fino a S11 bastava `count > 0`, e questo
    // payload -- cinque byte di header e un conteggio -- veniva
    // classificato come pieno. Ora e' troncamento, e fallisce chiuso.
    let mut senza_figlio = wkb_le_header(4);
    senza_figlio.extend_from_slice(&1_u32.to_le_bytes());
    assert!(forma(&senza_figlio).is_err());
}

/// **Il difetto che il lotto S11 chiude.**
///
/// Un contenitore e' vuoto quando non contiene niente di non vuoto, e
/// fino a `f7b6d79` la classificazione si fermava al conteggio di primo
/// livello: ognuno di questi payload dichiara almeno un figlio, e ognuno
/// e' semanticamente vuoto.
#[test]
fn wkb_shape_scende_nei_figli_delle_collection() {
    let casi: Vec<(&str, Vec<u8>, WkbShape)> = vec![
        (
            "GEOMETRYCOLLECTION (POINT EMPTY)",
            collezione(7, &[punto_vuoto()]),
            WkbShape::Empty,
        ),
        (
            "MULTIPOINT (EMPTY)",
            collezione(4, &[punto_vuoto()]),
            WkbShape::Empty,
        ),
        (
            "MULTIPOLYGON (POLYGON EMPTY)",
            collezione(6, &[poligono(&[])]),
            WkbShape::Empty,
        ),
        (
            "MULTIPOLYGON (POLYGON con un anello senza punti)",
            collezione(6, &[poligono(&[0])]),
            WkbShape::Empty,
        ),
        (
            "GEOMETRYCOLLECTION (CIRCULARSTRING EMPTY)",
            collezione(7, &[collezione(8, &[])]),
            WkbShape::Empty,
        ),
        // Le due asimmetriche provano che i fratelli vengono davvero
        // raggiunti: per leggere il secondo figlio bisogna aver misurato
        // il primo, e un offset sbagliato darebbe l'altra risposta.
        (
            "GEOMETRYCOLLECTION (POINT EMPTY, POINT (1 2))",
            collezione(7, &[punto_vuoto(), punto(1.0, 2.0)]),
            WkbShape::NonEmpty,
        ),
        (
            "GEOMETRYCOLLECTION (POINT (1 2), POINT EMPTY)",
            collezione(7, &[punto(1.0, 2.0), punto_vuoto()]),
            WkbShape::NonEmpty,
        ),
        (
            "GEOMETRYCOLLECTION (POINT EMPTY, POINT EMPTY)",
            collezione(7, &[punto_vuoto(), punto_vuoto()]),
            WkbShape::Empty,
        ),
        (
            "MULTIPOLYGON (POLYGON EMPTY, POLYGON con un anello)",
            collezione(6, &[poligono(&[]), poligono(&[4])]),
            WkbShape::NonEmpty,
        ),
    ];
    for (nome, payload, atteso) in casi {
        assert_eq!(forma(&payload).unwrap(), atteso, "{nome}");
    }
}

/// L'annidamento non e' un caso limite: e' la forma in cui il vuoto si
/// nasconde meglio.
#[test]
fn wkb_shape_scende_negli_annidamenti() {
    let profondo = collezione(7, &[collezione(7, &[collezione(7, &[punto_vuoto()])])]);
    assert_eq!(forma(&profondo).unwrap(), WkbShape::Empty);

    let con_contenuto = collezione(7, &[collezione(7, &[punto(1.0, 2.0)])]);
    assert_eq!(forma(&con_contenuto).unwrap(), WkbShape::NonEmpty);
}

/// Scendere significa ricorrere, e ricorrere su input ostile senza tetto
/// significa esaurire lo stack: nove byte per livello bastano.
#[test]
fn wkb_shape_fallisce_chiuso_quando_il_budget_di_profondita_finisce() {
    let limiti = WkbLimits::default();
    let mut annidato = punto_vuoto();
    for _ in 0..=limiti.max_depth {
        annidato = collezione(7, &[annidato]);
    }
    assert!(forma(&annidato).is_err());

    // Un livello sotto il tetto resta classificabile: il budget non e' una
    // scusa per rifiutare tutto.
    let mut ammesso = punto_vuoto();
    for _ in 0..(limiti.max_depth - 1) {
        ammesso = collezione(7, &[ammesso]);
    }
    assert_eq!(forma(&ammesso).unwrap(), WkbShape::Empty);
}

/// Il secondo budget, nell'unita' del parser condiviso: **coordinate e
/// geometrie figlie**, non geometrie visitate.
///
/// La prima stesura addebitava la radice e ogni anello, e a quota stretta i
/// due percorsi divergevano in entrambi i versi. Qui si prova a quota due,
/// invece che con un payload da centomila anelli: piu' piccolo, e prova in
/// piu' che il tetto e' quello **configurato**.
#[test]
fn wkb_shape_fallisce_chiuso_quando_il_budget_di_componenti_finisce() {
    let due = WkbLimits {
        max_components: 2,
        ..WkbLimits::default()
    };

    // Tre punti in una sequenza: tre coordinate, una in piu' del tetto.
    assert!(wkb_shape(&sequenza(3), &due).is_err());
    assert_eq!(
        wkb_shape(&sequenza(2), &due).unwrap(),
        WkbShape::NonEmpty,
        "due coordinate stanno nel tetto"
    );

    // Tre figli in una collezione: il conteggio si addebita **prima** di
    // visitarli, come in `inspect_geometry`.
    let tre_figli = collezione(4, &[punto(1.0, 2.0), punto(3.0, 4.0), punto(5.0, 6.0)]);
    assert!(wkb_shape(&tre_figli, &due).is_err());

    // Un poligono con due anelli **vuoti** non costa niente: a pagare sono
    // i punti, non gli anelli. Era il caso che divergeva dal parser
    // condiviso.
    assert_eq!(
        wkb_shape(&poligono(&[0, 0]), &due).unwrap(),
        WkbShape::Empty
    );
}

/// La contabilita' e' **la stessa** del parser condiviso, non una simile.
///
/// E' il rilievo che ha riaperto il lotto: due tetti con lo stesso nome e
/// due unita' di misura diverse. La sonda non confronta il codice, confronta
/// gli **esiti**: per ogni payload ben formato e per ogni quota da zero a
/// dodici, accettare o rifiutare deve coincidere con `inspect_wkb`.
#[test]
fn il_budget_dei_componenti_coincide_con_quello_del_parser_condiviso() {
    let payload: Vec<(&str, Vec<u8>)> = vec![
        ("POINT", punto(1.0, 2.0)),
        ("POINT EMPTY", punto_vuoto()),
        ("LINESTRING EMPTY", sequenza(0)),
        ("LINESTRING 3 punti", sequenza(3)),
        ("POLYGON EMPTY", poligono(&[])),
        ("POLYGON un anello di 4", poligono(&[4])),
        // Due anelli di quattro punti, non due anelli vuoti: un anello vuoto
        // e' malformato per GEO-011 e il parser condiviso lo rifiuta, mentre
        // la classificazione del flag "empty" non giudica la struttura. Il
        // confronto riguarda il budget, e vale sui valori ben formati.
        ("POLYGON due anelli di 4", poligono(&[4, 4])),
        (
            "MULTIPOINT di 2",
            collezione(4, &[punto(1.0, 2.0), punto_vuoto()]),
        ),
        (
            "GEOMETRYCOLLECTION annidata",
            collezione(7, &[collezione(7, &[punto_vuoto()])]),
        ),
        (
            "MULTIPOLYGON di 2 poligoni",
            collezione(6, &[poligono(&[4]), poligono(&[])]),
        ),
    ];
    for (nome, byte) in payload {
        for quota in 0..=12_usize {
            let limiti = WkbLimits {
                max_components: quota,
                ..WkbLimits::default()
            };
            let nostro = wkb_shape(&byte, &limiti).is_ok();
            let condiviso = plenora_io_model::wkb::inspect_wkb(&byte, &limiti).is_ok();
            assert_eq!(
                nostro, condiviso,
                "{nome} a quota {quota}: la classificazione dice {nostro}, \
                     il parser condiviso dice {condiviso}"
            );
        }
    }
}

/// Il byte order non e' un dettaglio del punto: governa **ogni** intero
/// che la discesa legge.
///
/// La diagnostica differenziale del livello 2 su `1bd499d` ha trovato
/// queste righe mai eseguite: il parser ricorsivo era nuovo, e nessuna
/// sonda gli passava un payload big-endian. Un conteggio di figli letto
/// nell'endianess sbagliata non e' un errore che si nota: e' un numero
/// enorme o zero, cioe' un rifiuto o un «vuoto» falso.
#[test]
fn wkb_shape_scende_nei_figli_anche_in_big_endian() {
    let vuota = collezione_be(7, &[punto_be(f64::NAN, f64::NAN)]);
    assert_eq!(forma(&vuota).unwrap(), WkbShape::Empty);

    let piena = collezione_be(7, &[punto_be(f64::NAN, f64::NAN), punto_be(1.0, 2.0)]);
    assert_eq!(forma(&piena).unwrap(), WkbShape::NonEmpty);

    // Le due endianess convivono nello stesso albero: ogni figlio dichiara
    // la propria, ed e' cio' che rende sbagliato ereditarla dal padre.
    let mista = collezione(7, &[punto_be(f64::NAN, f64::NAN), punto_vuoto()]);
    assert_eq!(forma(&mista).unwrap(), WkbShape::Empty);

    assert!(forma(&collezione_be(7, &[punto_be(1.0, 2.0)])[..8]).is_err());
}

/// Il tetto per cella e' il primo dei tre, e viene dalla **configurazione**.
///
/// Provarlo con il default vorrebbe dire costruire una cella da 64 MiB;
/// provarlo con una quota stretta prova due cose in una riga -- che il
/// tetto si applica, e che e' quello passato e non quello predefinito.
#[test]
fn wkb_shape_rifiuta_una_cella_oltre_il_tetto_configurato() {
    let payload = collezione(7, &[punto(1.0, 2.0)]);
    let stretti = WkbLimits {
        max_cell_bytes: payload.len() - 1,
        ..WkbLimits::default()
    };
    assert!(wkb_shape(&payload, &stretti).is_err());

    let esatti = WkbLimits {
        max_cell_bytes: payload.len(),
        ..WkbLimits::default()
    };
    assert_eq!(wkb_shape(&payload, &esatti).unwrap(), WkbShape::NonEmpty);
}

/// Un aggregato non accetta qualunque figlio, e la regola e' **una sola**.
///
/// Un `MULTIPOINT` che contiene una `LINESTRING` non e' una geometria di cui
/// abbia senso chiedersi se sia vuota: `inspect_wkb` la rifiuta, e fino a
/// questo commit la classificazione la accettava e rispondeva. Il wrapper di
/// scrittura la intercettava prima -- quindi nessun file corrotto -- ma
/// l'invariante prometteva piu' del codice.
///
/// La tabella non e' riscritta qui: `membro_ammesso` e' la stessa che
/// `inspect_geometry` applica ai propri figli.
#[test]
fn wkb_shape_rifiuta_un_membro_di_tipo_non_ammesso() {
    let rifiutati = [
        (
            "MULTIPOINT con una LINESTRING",
            collezione(4, &[sequenza(2)]),
        ),
        (
            "MULTILINESTRING con un POINT",
            collezione(5, &[punto(1.0, 2.0)]),
        ),
        (
            "MULTIPOLYGON con un POINT",
            collezione(6, &[punto(1.0, 2.0)]),
        ),
        (
            "MULTIPOLYGON con una LINESTRING",
            collezione(6, &[sequenza(2)]),
        ),
    ];
    for (nome, payload) in rifiutati {
        assert!(forma(&payload).is_err(), "{nome}");
        assert!(
            plenora_io_model::wkb::inspect_wkb(&payload, &WkbLimits::default()).is_err(),
            "{nome}: e il parser condiviso lo rifiuta gia'"
        );
    }

    // `GEOMETRYCOLLECTION` accetta qualunque tipo, ed e' l'unico: una
    // regola che rifiutasse tutto sarebbe altrettanto sbagliata.
    let mista = collezione(7, &[punto_vuoto(), sequenza(0), poligono(&[])]);
    assert_eq!(forma(&mista).unwrap(), WkbShape::Empty);
    let mista_piena = collezione(7, &[punto_vuoto(), sequenza(2)]);
    assert_eq!(forma(&mista_piena).unwrap(), WkbShape::NonEmpty);
}

/// Il limite dichiarato: cio' che non sappiamo dimensionare non e' un
/// difetto del payload, e non viene rifiutato.
#[test]
fn wkb_shape_non_rifiuta_i_tipi_che_non_sa_dimensionare() {
    // Tipo 13 (Curve astratta): non trattato, safe-default non vuoto.
    // E7, decisione del titolare: tipo indeterminato ora rifiutato dalla visita severa.
    assert!(forma(&wkb_le_header(13)).is_err());

    // Dentro una collezione il limite si propaga: senza la lunghezza del
    // figlio, i fratelli non sono raggiungibili, e la risposta
    // conservativa vale per l'intero contenitore.
    //
    // Il figlio porta un conteggio oltre l'header perche' nove byte sono il
    // minimo che un figlio puo' occupare: e' l'unita' con cui il parser
    // condiviso giudica plausibile un conteggio, e un header nudo di cinque
    // byte viene rifiutato prima -- correttamente, e per un'altra ragione.
    let ignoto = [wkb_le_header(13), 0_u32.to_le_bytes().to_vec()].concat();
    let con_ignoto = collezione(7, std::slice::from_ref(&ignoto));
    // E7, decisione del titolare: tipo indeterminato ora rifiutato dalla visita severa.
    assert!(forma(&con_ignoto).is_err());

    let vuoto_poi_ignoto = collezione(7, &[punto_vuoto(), ignoto]);
    // E7, decisione del titolare: tipo indeterminato ora rifiutato dalla visita severa.
    assert!(forma(&vuoto_poi_ignoto).is_err());
}

#[test]
fn last_change_gpkg_contents_e_not_null_con_default_valido() {
    // Finding #12 follow-up: la DDL deve dichiarare NOT NULL e un
    // default valido, non solo compilarlo nell'INSERT del driver. Un
    // consumer che scriva altri record in gpkg_contents senza
    // fornire last_change deve trovare comunque un valore ISO 8601.
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    conn.execute(
        "INSERT INTO gpkg_contents (table_name, data_type, identifier, srs_id) \
             VALUES ('probe', 'features', 'probe', 4326)",
        [],
    )
    .unwrap();
    let last_change: String = conn
        .query_row(
            "SELECT last_change FROM gpkg_contents WHERE table_name = 'probe'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    // Formato dichiarato: `YYYY-MM-DDTHH:MM:SS.sssZ`.
    assert!(
        last_change.ends_with('Z') && last_change.contains('T'),
        "last_change atteso in formato ISO 8601 UTC: {last_change}"
    );
}

#[test]
fn integer_widths_are_exact_and_overflow_never_becomes_sql_null() {
    let values: ArrayRef = Arc::new(Int32Array::from(vec![7]));
    let overflow: ArrayRef = Arc::new(UInt64Array::from(vec![u64::MAX]));

    assert_eq!(
        arrow_cell_to_sql_ref(&values, 0).unwrap(),
        BorrowedSqlValue::Integer(7)
    );
    assert!(arrow_cell_to_sql_ref(&overflow, 0).is_err());
}

#[test]
fn undefined_and_dangling_srs_ids_fail_closed_with_raw_crs() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();

    let error = crs_for(&conn, 999_999).unwrap_err();
    assert_eq!(error.code, plenora_io_model::IoErrorCode::CrsUnresolved);
    assert_eq!(error.driver.as_deref(), Some("gpkg"));

    conn.execute("DELETE FROM gpkg_spatial_ref_sys WHERE srs_id = 4326", [])
        .unwrap();
    assert!(matches!(
        crs_for(&conn, 4326),
        Err(error) if error.code == plenora_io_model::IoErrorCode::CrsUnresolved
    ));
}

/// GEO-005: l'autorita' si normalizza solo in ASCII. `epſg` (U+017F) non e'
/// `EPSG`, e la maiuscola Unicode la rietichettava come tale.
#[test]
fn reader_uppercases_the_organization_in_ascii_only() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys \
         (srs_name, srs_id, organization, organization_coordsys_id, definition) \
         VALUES ('x', 900001, 'ep\u{17f}g', 3003, 'undefined'), \
                ('y', 900002, 'epsg', 3003, 'undefined')",
        [],
    )
    .unwrap();
    assert_eq!(
        crs_for(&conn, 900_001).unwrap().id.as_deref(),
        Some("EP\u{17f}G:3003")
    );
    assert_eq!(
        crs_for(&conn, 900_002).unwrap().id.as_deref(),
        Some("EPSG:3003")
    );
}

/// RFC 7946 uses longitude/latitude WGS84; `GeoPackage` registers EPSG:4326.
#[test]
fn writer_registers_crs84_as_native_wgs84() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    assert_eq!(register_srs(&conn, &crs("OGC:CRS84", None)).unwrap(), 4326);
}

/// La riga di WGS 84 porta il WKT canonico, che la regola dei lettori
/// rilegge `EPSG:4326`. Fino alla rilettura 11 era `GEOGCS["WGS 84"]`, che
/// non si risolve: un `GeoPackage` convertito in Shapefile si rileggeva non
/// risolto.
#[test]
fn la_riga_di_wgs84_porta_il_wkt_canonico() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    let crs = crs_for(&conn, 4326).unwrap();
    assert_eq!(crs.definition.as_deref(), Some(WKT_WGS84_GPKG));
    assert_eq!(
        plenora_io_model::crs_definizione::identificatore_wkt(WKT_WGS84_GPKG, None),
        Ok(Some("EPSG:4326".to_owned()))
    );
}

/// Un CRS senza identificatore e' un limite del `GeoPackage`, non un CRS
/// sbagliato: `unsupported` (fino alla rilettura 11 `crs`).
#[test]
fn un_crs_senza_identificatore_e_un_limite_del_bersaglio() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    let senza = LayerCrs {
        id: None,
        definition: None,
        srid: None,
    };
    assert!(matches!(
        register_srs(&conn, &senza),
        Err(error) if error.category == plenora_io_model::ErrorCategory::Unsupported
    ));
}

/// GEO-020: il codice di un catalogo locale non e' un codice di registro.
/// `POSTGIS:4326` non si lega mai alla riga EPSG:4326 built-in.
#[test]
fn writer_rejects_local_catalog_authority() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    for id in ["POSTGIS:4326", "mysql:3857", "SQLITE:900913"] {
        let error = register_srs(&conn, &crs(id, None)).unwrap_err();
        assert_eq!(error.category, plenora_io_model::ErrorCategory::Crs, "{id}");
    }
    assert_eq!(srs_rows(&conn), 3, "nessuna riga aggiunta");
}

/// Un `srs_id` gia' occupato da un'altra organizzazione/codice e' un rifiuto,
/// non un riuso silenzioso della riga esistente.
#[test]
fn writer_rejects_srs_id_owned_by_another_crs() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    let error = register_srs(&conn, &crs("ESRI:4326", None)).unwrap_err();
    assert_eq!(error.category, plenora_io_model::ErrorCategory::Crs);

    register_srs(&conn, &crs("ESRI:3857", None)).unwrap();
    let error = register_srs(&conn, &crs("EPSG:3857", None)).unwrap_err();
    assert_eq!(error.category, plenora_io_model::ErrorCategory::Crs);
    let (org, code): (String, i64) = conn
        .query_row(
            "SELECT organization, organization_coordsys_id FROM gpkg_spatial_ref_sys \
             WHERE srs_id = 3857",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((org.as_str(), code), ("ESRI", 3857));
}

/// Lo stesso CRS registrato da due layer riusa la riga: non e' un conflitto.
#[test]
fn writer_reuses_row_of_same_crs() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    assert_eq!(register_srs(&conn, &crs("epsg:4326", None)).unwrap(), 4326);
    assert_eq!(
        register_srs(&conn, &crs("EPSG:32632", None)).unwrap(),
        32632
    );
    assert_eq!(
        register_srs(&conn, &crs("EPSG:32632", None)).unwrap(),
        32632
    );
    assert_eq!(srs_rows(&conn), 4);
}

/// GEO-008: lo SRID dichiarato dal campo e' lo `srs_id`; l'identita' resta
/// quella di `crs_id`. Uno SRID che cade su una riga di un altro CRS e' un
/// rifiuto.
#[test]
fn writer_takes_srs_id_from_declared_srid() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    assert_eq!(
        register_srs(&conn, &crs("EPSG:3857", Some(900_913))).unwrap(),
        900_913
    );
    let (org, code): (String, i64) = conn
        .query_row(
            "SELECT organization, organization_coordsys_id FROM gpkg_spatial_ref_sys \
             WHERE srs_id = 900913",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((org.as_str(), code), ("EPSG", 3857));
    for srid in [4326, 0, -1] {
        let error = register_srs(&conn, &crs("EPSG:32632", Some(srid))).unwrap_err();
        assert_eq!(
            error.category,
            plenora_io_model::ErrorCategory::Crs,
            "{srid}"
        );
    }
}

fn crs(id: &str, srid: Option<i32>) -> LayerCrs {
    LayerCrs {
        id: Some(id.to_owned()),
        definition: None,
        srid,
    }
}

fn srs_rows(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM gpkg_spatial_ref_sys", [], |r| {
        r.get(0)
    })
    .unwrap()
}

/// L'ordine dichiarato e' quello dei valori, non del registro (GEO-001).
///
/// `GeoPackage` memorizza x = easting o longitudine qualunque sia il CRS: il
/// 4326 di sistema e' `lon_lat`. Fino alla 5.x la prova si chiamava
/// `gpkg_epsg_axis_orders_are_explicit` e fissava `lat_lon`, l'ordine con cui
/// EPSG registra il 4326. Un proiettato registrato con `definition =
/// 'undefined'` non dice se la proiezione e' polare, e l'ordine e' `unknown`;
/// con il WKT, gli assi decidono fra `easting_northing` e `other`.
#[test]
fn gpkg_axis_order_is_the_stored_one() {
    use plenora_io_model::crs::AxisOrder;
    const UTM: &str = r#"PROJCS["WGS 84 / UTM zone 32N",GEOGCS["WGS 84",AUTHORITY["EPSG","4326"]],PROJECTION["Transverse_Mercator"],UNIT["metre",1],AXIS["Easting",EAST],AXIS["Northing",NORTH],AUTHORITY["EPSG","32632"]]"#;
    const POLARE: &str = r#"PROJCS["WGS 84 / Antarctic Polar Stereographic",GEOGCS["WGS 84",AUTHORITY["EPSG","4326"]],PROJECTION["Polar_Stereographic"],UNIT["metre",1],AXIS["Easting",NORTH],AXIS["Northing",NORTH],AUTHORITY["EPSG","3031"]]"#;
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    register_srs(&conn, &crs("EPSG:3857", None)).unwrap();
    register_srs(
        &conn,
        &LayerCrs {
            id: Some("EPSG:32632".to_owned()),
            definition: Some(UTM.to_owned()),
            srid: None,
        },
    )
    .unwrap();
    register_srs(
        &conn,
        &LayerCrs {
            id: Some("EPSG:3031".to_owned()),
            definition: Some(POLARE.to_owned()),
            srid: None,
        },
    )
    .unwrap();

    assert_eq!(
        crs_for(&conn, 4326).unwrap().axis_order,
        AxisOrder::LongitudeLatitude
    );
    assert_eq!(crs_for(&conn, 3857).unwrap().axis_order, AxisOrder::Unknown);
    assert_eq!(
        crs_for(&conn, 32632).unwrap().axis_order,
        AxisOrder::EastingNorthing
    );
    assert_eq!(crs_for(&conn, 3031).unwrap().axis_order, AxisOrder::Other);
}

fn ids_with_spatial_hint(dataset: &dyn OpenDatasetHandle, spatial_pruning_hint: Bbox) -> Vec<i64> {
    let mut reader = dataset
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: Some(spatial_pruning_hint),
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    let mut ids = Vec::new();
    while let Some(batch) = reader.next_batch().unwrap() {
        ids.extend_from_slice(
            batch
                .column_by_name("id")
                .unwrap()
                .as_any()
                .downcast_ref::<Int64Array>()
                .unwrap()
                .values(),
        );
    }
    ids
}

// Il test copre in un solo scenario scrittura, registrazione dell'RTree e
// le tre letture (non registrato, registrato, hint invalido): spezzarlo
// duplicherebbe la fixture e ne perderebbe la sequenza.
#[allow(clippy::too_many_lines)]
#[test]
fn spatial_pruning_uses_only_registered_rtree_and_never_filters_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rtree.gpkg");
    let geometries = [
        to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(0.0, 0.0))).unwrap(),
        to_wkb(&geo_types::Geometry::LineString(
            geo_types::LineString::from(vec![(0.0, 0.0), (10.0, 10.0)]),
        ))
        .unwrap(),
        to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(0.5, 9.5))).unwrap(),
        to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(
            100.0, 100.0,
        )))
        .unwrap(),
    ];
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(
                geometries
                    .iter()
                    .map(|geometry| Some(geometry.as_slice()))
                    .collect::<Vec<_>>(),
            )),
            Arc::new(Int64Array::from(vec![1, 2, 3, 4])),
        ],
    )
    .unwrap();
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "features".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let driver = GpkgDriver;
    let mut writer = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gpkg_extensions (
                 table_name TEXT,
                 column_name TEXT,
                 extension_name TEXT NOT NULL,
                 definition TEXT NOT NULL,
                 scope TEXT NOT NULL
             );
             CREATE VIRTUAL TABLE rtree_features_geom
                 USING rtree(id, minx, maxx, miny, maxy);
             INSERT INTO rtree_features_geom VALUES (1, 0, 0, 0, 0);
             INSERT INTO rtree_features_geom VALUES (2, 0, 10, 0, 10);
             INSERT INTO rtree_features_geom VALUES (3, 0.5, 0.5, 9.5, 9.5);
             INSERT INTO rtree_features_geom VALUES (4, 100, 100, 100, 100);",
    )
    .unwrap();
    drop(conn);

    let hint = Bbox {
        minx: 0.0,
        miny: 9.0,
        maxx: 1.0,
        maxy: 10.0,
    };
    let unregistered = driver
        .open(Source::Path(path.clone()), opzioni_lettura())
        .unwrap();
    assert_eq!(
        unregistered.layers()[0]
            .contract
            .geometry
            .as_ref()
            .unwrap()
            .native_metadata["gpkg.rtree_index"],
        "false"
    );
    assert_eq!(
        ids_with_spatial_hint(unregistered.as_ref(), hint),
        vec![1, 2, 3, 4],
        "una tabella RTree non registrata deve essere ignorata"
    );
    drop(unregistered);

    let conn = Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO gpkg_extensions
             VALUES (?1, ?2, 'gpkg_rtree_index',
                     'http://www.geopackage.org/spec/#extension_rtree', 'write-only')",
        rusqlite::params!["features", "geom"],
    )
    .unwrap();
    drop(conn);

    let indexed = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    assert_eq!(
        indexed.layers()[0]
            .contract
            .geometry
            .as_ref()
            .unwrap()
            .native_metadata["gpkg.rtree_index"],
        "true"
    );
    assert_eq!(
        ids_with_spatial_hint(indexed.as_ref(), hint),
        vec![2, 3],
        "il vero positivo deve restare e il falso positivo bbox è ammesso"
    );
    assert_eq!(
        ids_with_spatial_hint(
            indexed.as_ref(),
            Bbox {
                minx: 1.0,
                miny: 1.0,
                maxx: -1.0,
                maxy: -1.0,
            },
        ),
        vec![1, 2, 3, 4],
        "un hint invalido deve essere ignorato"
    );
}

/// Una colonna che oscura l'alias della chiave di riga rende la
/// paginazione non deterministica, e il driver deve rifiutare il file.
///
/// Non serve un file corrotto: e' un `GeoPackage` sintatticamente valido,
/// scritto qui dal driver stesso e poi esteso con `ALTER TABLE`. Prima di
/// questo controllo il driver paginava sulla colonna utente senza dirlo,
/// con righe saltate o ripetute a seconda dei valori.
#[test]
fn una_colonna_che_oscura_il_rowid_viene_rifiutata() {
    for nome in ["rowid", "_rowid_", "OID"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shadow.gpkg");
        let schema: SchemaRef = Arc::new(Schema::new(vec![
            geometry_field("geom", "EPSG:4326"),
            Field::new("id", DataType::Int64, false),
        ]));
        let geometry =
            to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(0.0, 0.0))).unwrap();
        let batch = RecordBatch::try_new(
            schema.clone(),
            vec![
                Arc::new(BinaryArray::from(vec![Some(geometry.as_slice())])),
                Arc::new(Int64Array::from(vec![1])),
            ],
        )
        .unwrap();
        let plan = WritePlan {
            layers: vec![WriteLayer {
                name: "features".to_owned(),
                contract: DataContract::from_schema(schema).unwrap(),
            }],
        };
        let driver = GpkgDriver;
        let mut writer = driver
            .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
            .unwrap();
        writer.write(&batch).unwrap();
        writer.finish().unwrap();

        // Il file resta valido: aggiungiamo solo una colonna con un nome
        // che SQLite risolve come alias della chiave di riga.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA writable_schema=ON;").unwrap();
        conn.execute(
            "UPDATE sqlite_schema SET sql = substr(sql, 1, length(sql)-1) || ?1 || ')' WHERE name='features'",
            [format!(", \"{nome}\" INTEGER")],
        ).unwrap();
        drop(conn);

        // `expect_err` richiederebbe `Debug` sul trait object restituito
        // in caso di successo, che non lo implementa.
        match driver
            .open(Source::Path(path), opzioni_lettura())
            .and_then(rifiuta_oggetti_non_leggibili)
        {
            Ok(_) => panic!("colonna {nome}: il file doveva essere rifiutato"),
            Err(errore) => assert!(
                errore.to_string().contains("oscura l'alias"),
                "colonna {nome}: messaggio inatteso {errore}"
            ),
        }
    }
}

/// Un `GeoPackage` valido con la sola feature table `features` (colonne
/// `geom`, `id`), scritto dal driver stesso: la base che i test di questo
/// gruppo estendono con SQL per costruire i casi non conformi.
fn gpkg_con_un_layer_features(path: &std::path::Path) -> GpkgDriver {
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let geometry = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(0.0, 0.0))).unwrap();
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![Some(geometry.as_slice())])),
            Arc::new(Int64Array::from(vec![1])),
        ],
    )
    .unwrap();
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "features".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let driver = GpkgDriver;
    let mut writer = driver
        .create(Sink::Path(path.to_path_buf()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();

    driver
}

/// Due righe di `gpkg_geometry_columns` per la stessa tabella: due colonne
/// geometriche dichiarate. Il reader produceva un layer per riga, con lo stesso
/// nome, e in ciascuno l'altra geometria usciva come un BLOB qualunque: e' il
/// degrado a binario e la scelta al posto di chi legge che GEO-012 vieta.
#[test]
fn due_colonne_geometriche_per_la_stessa_tabella_sono_rifiutate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("due-geometrie.gpkg");
    let driver = gpkg_con_un_layer_features(&path);

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "ALTER TABLE features ADD COLUMN segreta_geom2 BLOB;
         INSERT INTO gpkg_geometry_columns VALUES ('features', 'segreta_geom2', 'POINT', 4326, 0, 0);",
    )
    .unwrap();
    drop(conn);

    match driver
        .open(Source::Path(path), opzioni_lettura())
        .and_then(rifiuta_oggetti_non_leggibili)
    {
        Ok(_) => panic!("una tabella con due geometrie non deve produrre layer"),
        Err(errore) => {
            assert_eq!(errore.code, plenora_io_model::IoErrorCode::Capability);
            // Errori senza dati: i nomi vengono dal file.
            assert!(!errore.message.contains("segreta"), "{}", errore.message);
            assert!(!errore.message.contains("features"), "{}", errore.message);
        }
    }
}

/// La stessa tabella fisica dichiarata due volte con nomi che differiscono
/// solo per maiuscole. `SQLite` risolve i nomi di tabella senza distinzione di
/// maiuscole ASCII: `features` e `FEATURES` sono la stessa tabella, con due
/// colonne geometriche. Il confronto esatto la apriva come due layer, ciascuno
/// con l'altra geometria degradata a binario (GEO-012).
#[test]
fn due_geometrie_sotto_nomi_di_tabella_che_differiscono_per_maiuscole_sono_rifiutate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("due-geometrie-maiuscole.gpkg");
    let driver = gpkg_con_un_layer_features(&path);

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "ALTER TABLE features ADD COLUMN geom2 BLOB;
         INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change, srs_id)
             SELECT 'FEATURES', data_type, 'FEATURES', last_change, srs_id
             FROM gpkg_contents WHERE table_name = 'features';
         INSERT INTO gpkg_geometry_columns VALUES ('FEATURES', 'geom2', 'POINT', 4326, 0, 0);",
    )
    .unwrap();
    drop(conn);

    match driver
        .open(Source::Path(path), opzioni_lettura())
        .and_then(rifiuta_oggetti_non_leggibili)
    {
        Ok(_) => panic!("la stessa tabella con due geometrie non deve produrre layer"),
        Err(errore) => {
            assert_eq!(errore.code, plenora_io_model::IoErrorCode::Capability);
            assert!(!errore.message.contains("geom2"), "{}", errore.message);
        }
    }
}

/// Una feature table di `gpkg_contents` senza la sua riga in
/// `gpkg_geometry_columns` (requisito 22) spariva dall'elenco dei layer: il
/// join la lasciava cadere e il file sembrava avere un layer in meno.
#[test]
fn una_feature_table_senza_colonna_geometrica_dichiarata_e_rifiutata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("feature-senza-geometria.gpkg");
    let driver = gpkg_con_un_layer_features(&path);

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE seconda (fid INTEGER PRIMARY KEY, geom BLOB);
         INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change, srs_id)
             SELECT 'seconda', data_type, 'seconda', last_change, srs_id
             FROM gpkg_contents WHERE table_name = 'features';",
    )
    .unwrap();
    drop(conn);

    match driver
        .open(Source::Path(path), opzioni_lettura())
        .and_then(rifiuta_oggetti_non_leggibili)
    {
        Ok(_) => panic!("un layer dichiarato e non elencabile non deve sparire"),
        Err(errore) => {
            assert_eq!(errore.code, plenora_io_model::IoErrorCode::Capability);
            assert!(!errore.message.contains("seconda"), "{}", errore.message);
        }
    }
}

/// Il verso opposto: una colonna di `gpkg_geometry_columns` la cui tabella non
/// e' una riga `features` di `gpkg_contents` -- assente, `attributes`, o
/// `Features` con un'altra grafia -- spariva dall'elenco dei layer.
#[test]
fn una_geometria_dichiarata_fuori_da_una_feature_table_e_rifiutata() {
    for scenario in [
        "INSERT INTO gpkg_geometry_columns VALUES ('seconda', 'geom', 'POINT', 4326, 0, 0);",
        "INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change, srs_id)
             SELECT 'seconda', 'attributes', 'seconda', last_change, srs_id
             FROM gpkg_contents WHERE table_name = 'features';
         INSERT INTO gpkg_geometry_columns VALUES ('seconda', 'geom', 'POINT', 4326, 0, 0);",
        "INSERT INTO gpkg_contents (table_name, data_type, identifier, last_change, srs_id)
             SELECT 'seconda', 'Features', 'seconda', last_change, srs_id
             FROM gpkg_contents WHERE table_name = 'features';
         INSERT INTO gpkg_geometry_columns VALUES ('seconda', 'geom', 'POINT', 4326, 0, 0);",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("geometria-senza-layer.gpkg");
        let driver = gpkg_con_un_layer_features(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE seconda (fid INTEGER PRIMARY KEY, geom BLOB); {scenario}"
        ))
        .unwrap();
        drop(conn);
        match driver
            .open(Source::Path(path), opzioni_lettura())
            .and_then(rifiuta_oggetti_non_leggibili)
        {
            Ok(_) => panic!("una geometria dichiarata non deve sparire: {scenario}"),
            Err(errore) => {
                assert_eq!(
                    errore.code,
                    plenora_io_model::IoErrorCode::Capability,
                    "{scenario}"
                );
                assert!(!errore.message.contains("seconda"), "{}", errore.message);
            }
        }
    }
}

/// Un nome di colonna geometrica dichiarato con maiuscole diverse da quelle
/// della tabella. `SQLite` risolve i nomi di colonna senza distinzione di
/// maiuscole ASCII: `GEOM` e' la colonna `geom`. Il confronto esatto la
/// esponeva due volte, come geometria e come attributo binario.
#[test]
fn la_colonna_geometrica_si_riconosce_come_la_riconosce_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("geometria-maiuscola.gpkg");
    let driver = gpkg_con_un_layer_features(&path);

    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "UPDATE gpkg_geometry_columns SET column_name = 'GEOM' WHERE table_name = 'features';",
    )
    .unwrap();
    drop(conn);

    let dataset = match driver.open(Source::Path(path), opzioni_lettura()) {
        Ok(dataset) => dataset,
        Err(errore) => panic!("apertura: {errore}"),
    };
    let layers = dataset.layers();
    assert_eq!(layers.len(), 1);
    let nomi: Vec<String> = layers[0]
        .contract
        .schema
        .fields()
        .iter()
        .map(|campo| campo.name().to_ascii_lowercase())
        .collect();
    assert_eq!(
        nomi,
        ["geom", "id", "fid"],
        "la geometria esce una volta sola"
    );
}

/// Regressione sul file che il fuzzing ha usato per portare il reader
/// oltre 4 GiB residenti: 32 KiB di `GeoPackage` in cui 228 byte sono
/// stati scritti nello spazio libero delle pagine. `SQLite` legge la
/// chiave del b-tree, ma il `rowid` che restituisce viene dal record, e i
/// due divergono: la pagina successiva ripeteva la stessa riga senza mai
/// avanzare il cursore.
///
/// Il file e' versionato in `fuzz/seeds/`, quindi la campagna lo ricarica
/// a ogni run e questa regressione resta coperta su entrambi i fronti.
#[test]
fn un_gpkg_che_non_fa_avanzare_la_paginazione_termina_con_errore() {
    let seme = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fuzz/seeds/gpkg_reader/paginazione-bloccata.gpkg");
    // Copiato in una directory temporanea: aprendolo `SQLite` puo'
    // affiancargli journal o WAL, e l'albero versionato resta pulito.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("paginazione-bloccata.gpkg");
    std::fs::copy(&seme, &path).unwrap();

    let driver = GpkgDriver;
    let Ok(dataset) = driver.open(Source::Path(path), opzioni_lettura()) else {
        // Il file e' corrotto: se una verifica a monte lo rifiuta prima
        // ancora di leggerlo, il non-avanzamento e' comunque irraggiungibile.
        return;
    };
    let mut reader = dataset
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();

    // Il tetto non e' una soglia di merito: prima della correzione questo
    // ciclo non terminava. Un limite basso trasforma la non terminazione
    // in un fallimento immediato invece che in un test appeso.
    for _ in 0..1_000 {
        match reader.next_batch() {
            Ok(None) => return,
            Ok(Some(_)) => {}
            Err(errore) => {
                assert!(
                    errore.to_string().contains("paginazione bloccata"),
                    "messaggio inatteso: {errore}"
                );
                return;
            }
        }
    }
    panic!("la lettura non e' terminata entro 1000 batch: la paginazione non avanza");
}

#[test]
fn round_trip_gpkg() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.gpkg");
    let wkb = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(
        12.5, 45.9,
    )))
    .unwrap();
    let geom = BinaryArray::from(vec![Some(wkb.as_slice()), Some(wkb.as_slice())]);
    let ids = Int64Array::from(vec![1i64, 2]);
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(schema.clone(), vec![Arc::new(geom), Arc::new(ids)]).unwrap();

    let driver = GpkgDriver;
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "vani".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let mut w = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    w.write(&batch).unwrap();
    w.finish().unwrap();

    let ds = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    assert_eq!(ds.layers().len(), 1);
    assert_eq!(ds.layers()[0].name, "vani");
    let mut reader = ds
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    let out = reader.next_batch().unwrap().unwrap();
    assert_eq!(out.num_rows(), 2);
    let gcol = out
        .column_by_name("geom")
        .unwrap()
        .as_any()
        .downcast_ref::<BinaryArray>()
        .unwrap();
    assert_eq!(gcol.value(0), wkb.as_slice());
    // id preservato come Int64
    let idcol = out
        .column_by_name("id")
        .unwrap()
        .as_any()
        .downcast_ref::<Int64Array>()
        .unwrap();
    assert_eq!(idcol.value(1), 2);
    assert!(reader.next_batch().unwrap().is_none());

    let mut attributes_only = ds
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: Some(vec![FieldId(1)]),
            projection_mode: ProjectionMode::Required,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    assert!(attributes_only.contract().contract.geometry.is_none());
    assert_eq!(attributes_only.contract().contract.schema.fields().len(), 1);
    let projected = attributes_only.next_batch().unwrap().unwrap();
    assert_eq!(projected.num_rows(), 2);
    assert_eq!(projected.num_columns(), 1);
    assert_eq!(projected.schema().field(0).name(), "id");

    let mut no_columns = ds
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: Some(Vec::new()),
            projection_mode: ProjectionMode::Required,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    let projected = no_columns.next_batch().unwrap().unwrap();
    assert_eq!(projected.num_rows(), 2);
    assert_eq!(projected.num_columns(), 0);
}

#[test]
fn round_trip_gpkg_preserves_xyzm_payload_and_native_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("zm.gpkg");
    let wkb = encode_wkb(
        &WkbGeometry {
            value: WkbValue::Point(WkbCoordinate {
                x: 1.0,
                y: 2.0,
                z: Some(3.0),
                m: Some(4.0),
            }),
            dimensions: CoordinateDimensions::Xyzm,
            srid: None,
        },
        WkbFlavor::Iso,
    )
    .unwrap();
    let schema: SchemaRef = Arc::new(Schema::new(vec![geometry_field("geom", "EPSG:4326")]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![Arc::new(BinaryArray::from(vec![Some(wkb.as_slice())]))],
    )
    .unwrap();
    let mut geometry = GeometryColumnContract::wkb_passthrough(
        FieldId(0),
        "geom",
        ResolvedCrs::new(Some("EPSG:4326".to_owned()), CrsKind::Geographic, None),
        true,
    );
    geometry.dimensions = CoordinateDimensions::Xyzm;
    geometry.srid = Some(4326);
    geometry.set_exact_geometry_types(vec![GeometryType::Point]);
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "zm".to_owned(),
            contract: DataContract::new(
                plenora_io_model::geometry::schema_from_native_fields(&schema, &geometry),
                Some(geometry),
            ),
        }],
    };
    let driver = GpkgDriver;
    let batch = RecordBatch::try_new(
        plan.layers[0].contract.schema.clone(),
        batch.columns().to_vec(),
    )
    .unwrap();
    let mut writer = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();

    let dataset = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    let geometry = dataset.layers()[0].contract.geometry.as_ref().unwrap();
    assert_eq!(geometry.dimensions, CoordinateDimensions::Xyzm);
    assert_eq!(geometry.srid, Some(4326));
    assert_eq!(geometry.geometry_types, vec![GeometryType::Point]);
    assert_eq!(
        geometry
            .native_metadata
            .get("gpkg.geometry_type_name")
            .map(String::as_str),
        Some("POINT")
    );
    let mut reader = dataset
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    let output = reader.next_batch().unwrap().unwrap();
    let geometry_array = output
        .column_by_name("geom")
        .unwrap()
        .as_any()
        .downcast_ref::<BinaryArray>()
        .unwrap();
    assert_eq!(geometry_array.value(0), wkb);
}

#[test]
fn write_two_layers_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multi.gpkg");
    let wkb = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(1.0, 2.0))).unwrap();

    let s0: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let b0 = RecordBatch::try_new(
        s0.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![Some(wkb.as_slice())])),
            Arc::new(Int64Array::from(vec![10i64])),
        ],
    )
    .unwrap();

    let s1: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("nome", DataType::Utf8, true),
    ]));
    let b1 = RecordBatch::try_new(
        s1.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![
                Some(wkb.as_slice()),
                Some(wkb.as_slice()),
            ])),
            Arc::new(StringArray::from(vec!["A", "B"])),
        ],
    )
    .unwrap();

    let driver = GpkgDriver;
    let plan = WritePlan {
        layers: vec![
            WriteLayer {
                name: "vani".to_owned(),
                contract: DataContract::from_schema(s0).unwrap(),
            },
            WriteLayer {
                name: "strade".to_owned(),
                contract: DataContract::from_schema(s1).unwrap(),
            },
        ],
    };
    let mut w = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    w.write_to_layer(LayerId(0), &b0).unwrap();
    w.write_to_layer(LayerId(1), &b1).unwrap();
    w.finish().unwrap();

    let ds = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    assert_eq!(ds.layers().len(), 2);
    let names: Vec<&str> = ds.layers().iter().map(|l| l.name.as_str()).collect();
    assert!(
        names.contains(&"vani") && names.contains(&"strade"),
        "layer: {names:?}"
    );

    // Ogni layer ha il suo conteggio righe (instradamento corretto).
    for l in ds.layers() {
        let expected = if l.name == "vani" { 1 } else { 2 };
        let mut r = ds
            .open_layer_reader(&ReadRequest {
                layer: l.id,
                projected_fields: None,
                projection_mode: ProjectionMode::BestEffort,
                pruning_predicate: None,
                spatial_pruning_hint: None,
                scope: ReadScope::default(),
                batch_target: BatchTarget::default(),
                cancellation: CancellationToken::default(),
            })
            .unwrap();
        let rb = r.next_batch().unwrap().unwrap();
        assert_eq!(rb.num_rows(), expected, "layer '{}'", l.name);
    }
}

#[test]
fn round_trip_non_wgs84_crs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m3857.gpkg");
    // Un punto in EPSG:3857 (Web Mercator).
    let wkb = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(
        1_113_194.0,
        5_621_521.0,
    )))
    .unwrap();
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:3857"),
        Field::new("id", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![Some(wkb.as_slice())])),
            Arc::new(Int64Array::from(vec![1i64])),
        ],
    )
    .unwrap();
    let driver = GpkgDriver;
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "l".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let mut w = driver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    w.write(&batch).unwrap();
    w.finish().unwrap();

    // Rilettura: il CRS NON è più 4326 fisso, è EPSG:3857.
    let ds = driver.open(Source::Path(path), opzioni_lettura()).unwrap();
    let crs = ds.layers()[0].contract.geometry.as_ref().unwrap().crs.id();
    assert_eq!(crs, Some("EPSG:3857"));
}

/// GEO-020 dal bordo del writer: `POSTGIS:4326` e' rifiutato prima di ogni
/// effetto e la destinazione non nasce, invece di finire legato a EPSG:4326.
#[test]
fn local_catalog_crs_is_rejected_before_publishing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("locale.gpkg");
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "POSTGIS:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "l".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let Err(error) = GpkgDriver.create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
    else {
        panic!("POSTGIS:4326 accettato dal writer GeoPackage");
    };
    assert_eq!(error.category, plenora_io_model::ErrorCategory::Unsupported);
    assert!(!path.exists());
}

/// Un `GeoPackage` minimo con `righe` punti, scritto dal driver stesso.
fn scrivi_punti(path: &std::path::Path, righe: i64) {
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let geometry = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(1.0, 2.0))).unwrap();
    let geometrie: Vec<Option<&[u8]>> = (0..righe).map(|_| Some(geometry.as_slice())).collect();
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(geometrie)),
            Arc::new(Int64Array::from((0..righe).collect::<Vec<_>>())),
        ],
    )
    .unwrap();
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "features".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let mut writer = GpkgDriver
        .create(Sink::Path(path.to_path_buf()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();
}

/// Le righe lette dal primo layer, attraverso il driver.
fn righe_lette(path: &std::path::Path) -> usize {
    let dataset = GpkgDriver
        .open(Source::Path(path.to_path_buf()), opzioni_lettura())
        .unwrap();
    let mut reader = dataset
        .open_layer_reader(&ReadRequest {
            layer: LayerId(0),
            projected_fields: None,
            projection_mode: ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: ReadScope::default(),
            batch_target: BatchTarget::default(),
            cancellation: CancellationToken::default(),
        })
        .unwrap();
    let mut totale = 0;
    while let Some(batch) = reader.next_batch().unwrap() {
        totale += batch.num_rows();
    }
    totale
}

/// L'apertura in lettura porta le difese che `SQLite` prescrive per i
/// database ostili, e le porta davvero: si leggono dal motore, non si
/// deducono dal codice che le imposta.
#[test]
fn l_apertura_in_lettura_porta_le_difese_per_i_file_non_fidati() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("difese.gpkg");
    scrivi_punti(&path, 3);

    let conn = apri_in_lettura(&path).unwrap();
    let intero = |pragma: &str| -> i64 {
        conn.query_row(&format!("PRAGMA {pragma}"), [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(intero("cell_size_check"), 1);
    assert_eq!(intero("trusted_schema"), 0);
    assert_eq!(intero("mmap_size"), 0);
    assert!(conn.db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE).unwrap());
    assert!(conn.is_readonly(rusqlite::MAIN_DB).unwrap());
    // Sola lettura: una scrittura e' un errore, non un effetto sul file.
    assert!(conn.execute_batch("CREATE TABLE intrusa (a)").is_err());
}

/// Una lettura non modifica mai il file ricevuto. Con un journal caldo
/// accanto, l'apertura in lettura-scrittura lo riapplicava al file
/// dell'utente; ora il rollback non e' possibile e la lettura si rifiuta
/// con un errore esplicito, lasciando file e journal come erano.
#[test]
fn una_lettura_non_modifica_il_file_ricevuto_nemmeno_con_un_journal_caldo() {
    let dir = tempfile::tempdir().unwrap();
    let origine = dir.path().join("origine.gpkg");
    scrivi_punti(&origine, 2_000);

    // Una transazione interrotta: con la cache di una pagina il motore
    // riversa le pagine nel file dopo averle salvate nel journal, e le
    // copie fatte a transazione aperta sono database con journal caldo.
    let conn = Connection::open(&origine).unwrap();
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA cache_size = 1; BEGIN;")
        .unwrap();
    conn.execute("UPDATE features SET id = id + 1000000", [])
        .unwrap();
    let copia = dir.path().join("copia.gpkg");
    let journal = dir.path().join("copia.gpkg-journal");
    let controllo = dir.path().join("controllo.gpkg");
    let journal_controllo = dir.path().join("controllo.gpkg-journal");
    for (file, accanto) in [(&copia, &journal), (&controllo, &journal_controllo)] {
        std::fs::copy(&origine, file).unwrap();
        std::fs::copy(dir.path().join("origine.gpkg-journal"), accanto).unwrap();
    }
    conn.execute_batch("ROLLBACK").unwrap();
    drop(conn);

    // Precondizione, provata e non presunta: il file copiato e' a meta'
    // della transazione (letto cosi' com'e', porta valori gia' modificati)
    // e il journal e' caldo (una connessione scrivibile lo riapplica,
    // riporta i valori originali e lo chiude). Fatto sulla copia di
    // controllo, per non toccare quella sotto prova.
    let massimo_grezzo = |path: &std::path::Path| -> i64 {
        let uri = format!("file:{}?immutable=1", path.display()).replace('\\', "/");
        let grezza = Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
        .unwrap();
        grezza
            .query_row("SELECT max(id) FROM features", [], |row| row.get(0))
            .unwrap()
    };
    assert!(
        massimo_grezzo(&copia) >= 1_000_000,
        "il file non e' a meta' transazione"
    );
    let riparata = Connection::open(&controllo).unwrap();
    let massimo: i64 = riparata
        .query_row("SELECT max(id) FROM features", [], |row| row.get(0))
        .unwrap();
    drop(riparata);
    assert!(massimo < 1_000_000, "il journal non e' stato riapplicato");
    assert!(!journal_controllo.exists(), "il journal non era caldo");

    let file_prima = std::fs::read(&copia).unwrap();
    let journal_prima = std::fs::read(&journal).unwrap();
    // Il journal viene rifiutato prima di SQLite, anche se vuoto o freddo.
    assert!(apri_in_lettura(&copia).is_err());
    let esito = GpkgDriver.open(Source::Path(copia.clone()), opzioni_lettura());
    assert!(
        esito.is_err(),
        "un database da riparare non si legge in sola lettura"
    );
    assert_eq!(std::fs::read(&copia).unwrap(), file_prima);
    assert_eq!(std::fs::read(&journal).unwrap(), journal_prima);
}

/// La sola lettura non esclude i `GeoPackage` in modalita' WAL chiusi
/// regolarmente: l'intestazione dice WAL, i file accessori non ci sono, e
/// il file si legge per intero.
#[test]
fn un_geopackage_in_modalita_wal_si_legge_in_sola_lettura() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal.gpkg");
    scrivi_punti(&path, 5);
    let conn = Connection::open(&path).unwrap();
    let modo: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(modo, "wal");
    conn.execute("UPDATE features SET id = id + 1", []).unwrap();
    drop(conn);
    assert!(!dir.path().join("wal.gpkg-wal").exists());

    assert_eq!(righe_lette(&path), 5);
}

/// Il genere del CRS di `gpkg_spatial_ref_sys` viene dalla parola della radice
/// della definizione: su c0e84cb si cercava `PROJCS[` nel testo, e il 3003 con
/// una definizione `PROJECTEDCRS[...]` usciva geografico, `lon_lat`. Un
/// `EPSG:4326` registrato con un `PROJCS` si contraddice: prima vinceva
/// l'identificatore, geografico sui dati proiettati.
#[test]
fn il_genere_della_riga_srs_viene_dalla_radice() {
    use plenora_io_model::crs::AxisOrder;
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    let proiettato = r#"PROJECTEDCRS["Monte Mario / Italy zone 1",BASEGEOGCRS["Monte Mario",DATUM["Monte Mario",ELLIPSOID["International 1924",6378388,297]]],CONVERSION["Italy zone 1",METHOD["Transverse Mercator"]],CS[Cartesian,2],AXIS["easting",east],AXIS["northing",north],LENGTHUNIT["metre",1],ID["EPSG",3003]]"#;
    let utm_wkt1 = r#"PROJCS ["UTM 32N",GEOGCS["WGS 84"],PROJECTION["Transverse_Mercator"],UNIT["metre",1],AXIS["E",EAST],AXIS["N",NORTH]]"#;
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys \
         (srs_name, srs_id, organization, organization_coordsys_id, definition) \
         VALUES ('a', 3003, 'EPSG', 3003, ?1), ('b', 900001, 'EPSG', 4326, ?2)",
        [proiettato, utm_wkt1],
    )
    .unwrap();
    let crs = crs_for(&conn, 3003).unwrap();
    assert_eq!(
        (crs.kind, crs.axis_order),
        (CrsKind::Projected, AxisOrder::EastingNorthing)
    );
    let errore = crs_for(&conn, 900_001).unwrap_err();
    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Crs);
    assert_eq!(errore.driver.as_deref(), Some("gpkg"));
}

// --- rilettura 9 -------------------------------------------------------------

/// Un `GeoPackage` con due layer, `vani` e `strade`, entrambi in `EPSG:4326`.
fn due_layer(path: &std::path::Path) {
    let wkb = to_wkb(&geo_types::Geometry::Point(geo_types::Point::new(1.0, 2.0))).unwrap();
    let schema: SchemaRef = Arc::new(Schema::new(vec![
        geometry_field("geom", "EPSG:4326"),
        Field::new("id", DataType::Int64, false),
    ]));
    let batch = RecordBatch::try_new(
        schema.clone(),
        vec![
            Arc::new(BinaryArray::from(vec![Some(wkb.as_slice())])),
            Arc::new(Int64Array::from(vec![1_i64])),
        ],
    )
    .unwrap();
    let layer = |name: &str| WriteLayer {
        name: name.to_owned(),
        contract: DataContract::from_schema(schema.clone()).unwrap(),
    };
    let plan = WritePlan {
        layers: vec![layer("vani"), layer("strade")],
    };
    let mut writer = GpkgDriver
        .create(Sink::Path(path.to_path_buf()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write_to_layer(LayerId(0), &batch).unwrap();
    writer.write_to_layer(LayerId(1), &batch).unwrap();
    writer.finish().unwrap();
}

/// Registra una riga di `gpkg_spatial_ref_sys` e la assegna ai layer nominati.
fn riassegna_srs(path: &std::path::Path, tabelle: &[&str], riga: Option<(&str, i64, &str)>) {
    let conn = Connection::open(path).unwrap();
    let srs_id = 900_001_i64;
    if let Some((organizzazione, codice, definizione)) = riga {
        conn.execute(
            "INSERT INTO gpkg_spatial_ref_sys \
             (srs_name, srs_id, organization, organization_coordsys_id, definition) \
             VALUES ('x', ?1, ?2, ?3, ?4)",
            rusqlite::params![srs_id, organizzazione, codice, definizione],
        )
        .unwrap();
    }
    for tabella in tabelle {
        conn.execute(
            "UPDATE gpkg_geometry_columns SET srs_id = ?1 WHERE table_name = ?2",
            rusqlite::params![srs_id, tabella],
        )
        .unwrap();
        conn.execute(
            "UPDATE gpkg_contents SET srs_id = ?1 WHERE table_name = ?2",
            rusqlite::params![srs_id, tabella],
        )
        .unwrap();
    }
}

fn richiesta(layer: LayerId) -> ReadRequest {
    ReadRequest {
        layer,
        projected_fields: None,
        projection_mode: ProjectionMode::BestEffort,
        pruning_predicate: None,
        spatial_pruning_hint: None,
        scope: ReadScope::default(),
        batch_target: BatchTarget::default(),
        cancellation: CancellationToken::default(),
    }
}

fn id_del_layer(dataset: &dyn OpenDatasetHandle, nome: &str) -> LayerId {
    dataset
        .layers()
        .iter()
        .find(|layer| layer.name == nome)
        .map(|layer| layer.id)
        .unwrap()
}

/// Rilettura 9, punto 2: un layer il cui CRS non passa le verifiche comuni
/// (qui una definizione PROJ, malformata per GEO-005) o non si risolve
/// (organizzazione `NONE`, riga mancante) non rende illeggibile l'altro. Su
/// b4d8064 l'apertura falliva per tutti, e `read --layer` del layer sano con
/// lei.
#[test]
fn un_layer_dal_crs_rifiutato_non_chiude_gli_altri() {
    let righe: [Option<(&str, i64, &str)>; 3] = [
        Some(("EPSG", 4326, "+proj=longlat +datum=WGS84")),
        Some(("NONE", 0, "undefined")),
        // Nessuna riga: lo `srs_id` del layer non esiste.
        None,
    ];
    for riga in righe {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("due.gpkg");
        due_layer(&path);
        riassegna_srs(&path, &["vani"], riga);
        let dataset = match GpkgDriver.open(Source::Path(path.clone()), opzioni_lettura()) {
            Ok(dataset) => dataset,
            Err(errore) => panic!("{riga:?}: {errore}"),
        };
        let vani = id_del_layer(dataset.as_ref(), "vani");
        let strade = id_del_layer(dataset.as_ref(), "strade");
        assert!(dataset.rifiuto_del_layer(strade).is_none(), "{riga:?}");
        let rifiuto = dataset.rifiuto_del_layer(vani).expect("vani e' rifiutato");
        assert_eq!(dataset.righe_stimate(vani), None);
        assert_eq!(
            rifiuto.category,
            plenora_io_model::ErrorCategory::Crs,
            "{riga:?}"
        );
        let Err(errore) = dataset.open_layer_reader(&richiesta(vani)) else {
            panic!("{riga:?}: il layer rifiutato si legge");
        };
        assert_eq!(errore.category, plenora_io_model::ErrorCategory::Crs);
        let mut reader = dataset.open_layer_reader(&richiesta(strade)).unwrap();
        let mut righe_lette = 0;
        while let Some(batch) = reader.next_batch().unwrap() {
            righe_lette += batch.num_rows();
        }
        assert_eq!(righe_lette, 1, "{riga:?}");
    }
}

/// Se nessun layer si legge, l'apertura fallisce con il primo rifiuto, come
/// prima.
#[test]
fn se_tutti_i_layer_sono_rifiutati_i_motivi_restano_disponibili() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("due.gpkg");
    due_layer(&path);
    riassegna_srs(
        &path,
        &["vani", "strade"],
        Some(("EPSG", 4326, "+proj=longlat +datum=WGS84")),
    );
    let dataset = GpkgDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    assert_eq!(dataset.layers().len(), 2);
    for layer in dataset.layers() {
        let error = dataset.rifiuto_del_layer(layer.id).unwrap();
        assert_eq!(error.category, plenora_io_model::ErrorCategory::Crs);
        assert!(dataset.open_layer_reader(&richiesta(layer.id)).is_err());
    }
}

/// Rilettura 9, punto 1 nel `GeoPackage`: `EPSG:4326` registrato con una
/// definizione `LOCAL_CS` e' `crs`. Su b4d8064 il genere restava ignoto e il
/// CRS usciva risolto.
#[test]
fn un_identificatore_geografico_su_un_local_cs_e_crs() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys \
         (srs_name, srs_id, organization, organization_coordsys_id, definition) \
         VALUES ('x', 900001, 'EPSG', 4326, ?1)",
        [r#"LOCAL_CS["site",LOCAL_DATUM["d",0],UNIT["metre",1],AXIS["X",EAST],AXIS["Y",NORTH]]"#],
    )
    .unwrap();
    let errore = crs_for(&conn, 900_001).unwrap_err();
    assert_eq!(errore.code, plenora_io_model::IoErrorCode::Crs);
    assert_eq!(errore.driver.as_deref(), Some("gpkg"));
}

/// Rilettura 9, punto 3: la definizione di `gpkg_spatial_ref_sys` ha il tetto
/// comune, e oltre il tetto `SQLite` non la consegna. Su b4d8064 si leggeva per
/// intero e il genere usciva dal lettore stretto dopo averla tokenizzata.
#[test]
fn la_definizione_della_riga_srs_ha_il_tetto() {
    use plenora_io_model::crs_definizione::MAX_BYTE_DEFINIZIONE_CRS;
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    let mut lunga = String::from(r#"GEOGCS["x""#);
    while lunga.len() <= MAX_BYTE_DEFINIZIONE_CRS {
        lunga.push_str(",1");
    }
    lunga.push(']');
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys \
         (srs_name, srs_id, organization, organization_coordsys_id, definition) \
         VALUES ('x', 900001, 'EPSG', 4326, ?1)",
        [&lunga],
    )
    .unwrap();
    let errore = crs_for(&conn, 900_001).unwrap_err();
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::ResourceLimit
    );
    assert_eq!(errore.driver.as_deref(), Some("gpkg"));
    assert!(!errore.message.contains("GEOGCS"), "{}", errore.message);
}

/// Rilettura 10, punto 4: il tetto e' sui byte UTF-8 della definizione, non sui
/// byte della codifica del database. In un `GeoPackage` UTF-16 una definizione
/// ASCII di 600 KB ne misura 1,2 M nella codifica del database: su b7a6c94 la
/// guardia SQL la rifiutava sotto il tetto di 1 MiB. Una CJK che sta sotto il
/// tetto in UTF-16 e lo supera in UTF-8 si rifiuta, con la stessa categoria.
#[test]
fn il_tetto_della_definizione_e_in_utf8_anche_in_un_database_utf16() {
    use plenora_io_model::crs_definizione::MAX_BYTE_DEFINIZIONE_CRS;
    let definizione = |nome: &str| {
        format!(
            "GEOGCS[\"{nome}\",DATUM[\"D\",SPHEROID[\"S\",6378137,298.257223563]],\
             PRIMEM[\"G\",0],UNIT[\"degree\",0.0174532925199433]]"
        )
    };
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA encoding = 'UTF-16le';").unwrap();
    init_gpkg(&conn).unwrap();
    let codifica: String = conn
        .query_row("PRAGMA encoding", [], |riga| riga.get(0))
        .unwrap();
    assert_eq!(codifica, "UTF-16le", "il database della prova e' UTF-16");

    let ascii = definizione(&"a".repeat(600_000));
    assert!(ascii.len() < MAX_BYTE_DEFINIZIONE_CRS && 2 * ascii.len() > MAX_BYTE_DEFINIZIONE_CRS);
    let cjk = definizione(&"\u{4e2d}".repeat(400_000));
    assert!(cjk.len() > MAX_BYTE_DEFINIZIONE_CRS && 2 * 400_000 < MAX_BYTE_DEFINIZIONE_CRS);
    for (srs_id, testo) in [(900_001, &ascii), (900_002, &cjk)] {
        conn.execute(
            "INSERT INTO gpkg_spatial_ref_sys \
             (srs_name, srs_id, organization, organization_coordsys_id, definition) \
             VALUES ('x', ?1, 'EPSG', 4326, ?2)",
            rusqlite::params![srs_id, testo],
        )
        .unwrap();
    }
    let crs = crs_for(&conn, 900_001).expect("sotto il tetto in UTF-8");
    assert_eq!(crs.definition.as_deref().map(str::len), Some(ascii.len()));
    let errore = crs_for(&conn, 900_002).unwrap_err();
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::ResourceLimit
    );
    assert_eq!(errore.driver.as_deref(), Some("gpkg"));
}

/// Rilettura 9, punto 7: un BOM iniziale non fa parte della definizione. Su
/// b4d8064 la riga si leggeva malformata.
#[test]
fn un_bom_iniziale_della_definizione_si_toglie() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    conn.execute(
        "INSERT INTO gpkg_spatial_ref_sys \
         (srs_name, srs_id, organization, organization_coordsys_id, definition) \
         VALUES ('x', 900001, 'EPSG', 4326, ?1)",
        ["\u{feff}GEOGCS[\"WGS 84\",DATUM[\"WGS_1984\",SPHEROID[\"WGS 84\",6378137,298.257223563]],PRIMEM[\"Greenwich\",0],UNIT[\"degree\",0.0174532925199433],AUTHORITY[\"EPSG\",\"4326\"]]"],
    )
    .unwrap();
    let crs = crs_for(&conn, 900_001).unwrap();
    assert_eq!(crs.kind, CrsKind::Geographic);
    let definizione = crs.definition.clone().unwrap();
    assert!(definizione.starts_with("GEOGCS["), "{definizione}");
    plenora_io_model::crs::verifica_crs_emesso(&plenora_io_model::crs::CrsResolution::Resolved(
        crs,
    ))
    .unwrap();
}

mod affinity;
mod storage_schema;

/// Il vecchio open in sola lettura includeva righe presenti soltanto nel WAL.
/// Il driver rifiuta ora il set incompleto, senza ignorare transazioni.
#[test]
fn companion_wal_non_fidato_non_cambia_le_righe_in_silenzio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("companion.gpkg");
    scrivi_punti(&path, 5);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    conn.execute("DELETE FROM features", []).unwrap();
    let wal = dir.path().join("companion.gpkg-wal");
    let prima = std::fs::read(&wal).unwrap();
    assert!(prima.len() > 32);
    let grezza = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .unwrap();
    let righe: i64 = grezza
        .query_row("SELECT COUNT(*) FROM features", [], |r| r.get(0))
        .unwrap();
    assert_eq!(righe, 0, "la sola lettura applica il WAL");
    let Err(errore) = GpkgDriver.open(Source::Path(path.clone()), opzioni_lettura()) else {
        panic!("WAL accettato");
    };
    assert!(errore
        .to_string()
        .contains("companion SQLite WAL/SHM/journal non ammesso"));
    assert_eq!(std::fs::read(&wal).unwrap(), prima);
    drop(grezza);
    drop(conn);
    assert_eq!(righe_lette(&path), 0, "il file consolidato resta leggibile");
}

#[test]
fn companion_sqlite_anche_vuoto_o_malformato_viene_rifiutato() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("companion.gpkg");
    scrivi_punti(&path, 5);
    for suffix in ["-wal", "-shm", "-journal"] {
        let companion = dir.path().join(format!("companion.gpkg{suffix}"));
        for bytes in [b"".as_slice(), b"WAL non fidato".as_slice()] {
            std::fs::write(&companion, bytes).unwrap();
            assert!(GpkgDriver
                .open(Source::Path(path.clone()), opzioni_lettura())
                .is_err());
            assert_eq!(std::fs::read(&companion).unwrap(), bytes);
        }
        std::fs::remove_file(companion).unwrap();
    }
    assert_eq!(righe_lette(&path), 5);
}

#[test]
fn uri_sqlite_conserva_i_caratteri_del_nome() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spazio %23 # caff\u{00e8}.gpkg");
    scrivi_punti(&path, 5);
    assert_eq!(righe_lette(&path), 5);
    assert!(!dir
        .path()
        .join("spazio %23 # caff\u{00e8}.gpkg-wal")
        .exists());
}

#[test]
fn companion_comparso_durante_il_layer_impedisce_il_successo() {
    for suffix in ["-wal", "-shm", "-journal"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("finale.gpkg");
        scrivi_punti(&path, 5);
        let dataset = GpkgDriver
            .open(Source::Path(path.clone()), opzioni_lettura())
            .unwrap();
        let sqlite_path = percorso_sqlite(&path).unwrap();
        controlla_companion(&sqlite_path).unwrap();
        let schema = Arc::new(Schema::empty());
        let mut reader = GpkgReader {
            remaining: u64::MAX,
            conn: apri_percorso_sqlite(&sqlite_path).unwrap(),
            sqlite_path,
            sql: "SELECT rowid FROM features WHERE (?1 IS NULL OR rowid > ?1) ORDER BY rowid LIMIT ?2".to_owned(),
            spatial_hint: None,
            schema: schema.clone(),
            include_geometry: false,
            attrs: vec![],
            batch_sizer: plenora_io_core::AdaptiveBatchSizer::new(schema.as_ref(), plenora_io_core::request::BatchTarget::default()),
            last_rowid: None,
            layer_srs_id: 4326,
            layer: dataset.layers()[0].clone(),
            loss: LossReport::default(),
            reported: BTreeSet::new(),
        };
        assert_eq!(reader.next_batch().unwrap().unwrap().num_rows(), 5);
        std::fs::write(dir.path().join(format!("finale.gpkg{suffix}")), b"").unwrap();
        let error = reader.next_batch().unwrap_err();
        assert!(error.to_string().contains("companion SQLite"));
    }
}

#[cfg(windows)]
#[test]
fn nomi_win32_ambigui_rifiutati_prima_di_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let canonical = dir.path().canonicalize().unwrap();
    for name in [
        "a.gpkg.", "a.gpkg ", "CON", "NUL", "NUL.gpkg", "COM1", "LPT1",
    ] {
        let path = canonical.join(name);
        std::fs::write(&path, b"file esteso distinto").unwrap();
        assert!(
            percorso_sqlite(&path)
                .unwrap_err()
                .to_string()
                .contains("ambiguo o riservato"),
            "{name}"
        );
    }
    let changed = PathBuf::from(format!(r"{}\interno\..\a.gpkg", canonical.display()));
    assert!(percorso_win32(&changed).is_err());
}

#[cfg(windows)]
#[test]
fn percorso_unc_esteso_e_lungo_hanno_esito_esplicito() {
    let unc = std::path::Path::new(r"\\?\UNC\server\share\a.gpkg");
    assert_eq!(
        percorso_win32(unc).unwrap(),
        PathBuf::from(r"\\server\share\a.gpkg")
    );
    for bad in [r"\\?\UNC\server\share\a.gpkg.", r"\\?\UNC\server\share\NUL"] {
        assert!(percorso_win32(std::path::Path::new(bad)).is_err());
    }
    let dir = tempfile::tempdir().unwrap();
    let long = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("a".repeat(120))
        .join("b".repeat(120));
    std::fs::create_dir_all(&long).unwrap();
    let path = long.join("a.gpkg");
    std::fs::write(&path, b"presente").unwrap();
    assert!(percorso_sqlite(&path)
        .unwrap_err()
        .to_string()
        .contains("MAX_PATH"));
}

#[test]
fn nome_controllato_e_nome_aperto_sono_identici() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spazio % # caff\u{00e8}.gpkg");
    scrivi_punti(&path, 5);
    let checked = percorso_sqlite(&path).unwrap();
    let conn = apri_percorso_sqlite(&checked).unwrap();
    let opened: String = conn
        .query_row("PRAGMA database_list", [], |r| r.get(2))
        .unwrap();
    assert_eq!(opened.as_bytes(), checked.as_os_str().as_encoded_bytes());
}

#[cfg(unix)]
#[test]
fn nome_unix_non_utf8_conservato_byte_per_byte() {
    use std::os::unix::ffi::OsStrExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"nome\xff.gpkg. "));
    let source = dir.path().join("source.gpkg");
    scrivi_punti(&source, 5);
    std::fs::copy(source, &path).unwrap();
    let checked = percorso_sqlite(&path).unwrap();
    assert_eq!(checked.as_os_str().as_bytes(), path.as_os_str().as_bytes());
    assert_eq!(righe_lette(&path), 5);
    let mut companion = checked.into_os_string();
    companion.push("-wal");
    std::fs::write(companion, b"").unwrap();
    assert!(apri_in_lettura(&path).is_err());
}

mod identity_plan;

#[test]
fn r1_stale_wal_is_never_published_beside_a_new_database() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old.db");
    let conn = Connection::open(&old).unwrap();
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0; CREATE TABLE intrusa(x TEXT); INSERT INTO intrusa VALUES ('foreign');").unwrap();
    let old_wal = std::fs::read(dir.path().join("old.db-wal")).unwrap();
    assert!(!old_wal.is_empty());
    let path = dir.path().join("out.gpkg");
    let wal = dir.path().join("out.gpkg-wal");
    std::fs::write(&wal, &old_wal).unwrap();
    let schema = Arc::new(Schema::new(vec![geometry_field("geom", "EPSG:4326")]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "layer".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let error = GpkgDriver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .err()
        .unwrap();
    assert_eq!(error.code, plenora_io_model::IoErrorCode::OutputExists);
    assert!(!path.exists());
    assert_eq!(std::fs::read(wal).unwrap(), old_wal);
}

#[test]
fn r1_companion_appearing_after_create_blocks_publication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("custom-name.gpkg");
    let schema = Arc::new(Schema::new(vec![geometry_field("geom", "EPSG:4326")]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "layer".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    let writer = GpkgDriver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    std::fs::write(dir.path().join("custom-name.gpkg-journal"), b"foreign").unwrap();
    assert_eq!(
        writer.finish().err().unwrap().code,
        plenora_io_model::IoErrorCode::OutputExists
    );
    assert!(!path.exists());
}

fn rifiuta_oggetti_non_leggibili(
    dataset: Box<dyn OpenDatasetHandle>,
) -> Result<Box<dyn OpenDatasetHandle>> {
    for layer in dataset.layers() {
        if let Some(error) = dataset.rifiuto_del_layer(layer.id) {
            return Err(error);
        }
    }
    Ok(dataset)
}

#[test]
fn r2_oggetti_non_leggibili_conservano_indici_e_motivi() {
    use plenora_io_model::CapabilityReason as R;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("objects.gpkg");
    due_layer(&path);
    let conn = Connection::open(&path).unwrap();
    let cases = [
        (
            "a_view",
            "CREATE VIEW a_view AS SELECT * FROM strade",
            "features",
            "geometry",
            R::ObjectView,
        ),
        (
            "b_attributes",
            "CREATE TABLE b_attributes(id INTEGER)",
            "attributes",
            "geometry",
            R::ObjectAttributes,
        ),
        (
            "c_tiles",
            "CREATE TABLE c_tiles(id INTEGER)",
            "tiles",
            "geometry",
            R::ObjectTiles,
        ),
        (
            "d_missing",
            "SELECT 1",
            "features",
            "geometry",
            R::ObjectMissing,
        ),
        (
            "e_composite",
            "CREATE TABLE e_composite(a INTEGER,b INTEGER,geom BLOB,PRIMARY KEY(a,b))",
            "features",
            "geom",
            R::ObjectPrimaryKey,
        ),
        (
            "f_text",
            "CREATE TABLE f_text(id TEXT PRIMARY KEY,geom BLOB)",
            "features",
            "geom",
            R::ObjectPrimaryKey,
        ),
        (
            "g_column",
            "CREATE TABLE g_column(id INTEGER PRIMARY KEY,geom BLOB)",
            "features",
            "absent",
            R::ObjectGeometryColumnMissing,
        ),
    ];
    for (name, ddl, kind, geometry, _) in cases {
        conn.execute_batch(ddl).unwrap();
        conn.execute(
            "INSERT INTO gpkg_contents(table_name,data_type,srs_id) VALUES (?1,?2,4326)",
            [name, kind],
        )
        .unwrap();
        if kind == "features" {
            conn.execute(
                "INSERT INTO gpkg_geometry_columns VALUES (?1,?2,'POINT',4326,0,0)",
                [name, geometry],
            )
            .unwrap();
        }
    }
    drop(conn);
    for _ in 0..2 {
        let ds = GpkgDriver
            .open(Source::Path(path.clone()), opzioni_lettura())
            .unwrap();
        assert_eq!(ds.layers().len(), cases.len() + 2);
        for (index, (name, _, _, _, reason)) in cases.iter().enumerate() {
            let layer = &ds.layers()[index];
            assert_eq!(&layer.name, name);
            assert_eq!(layer.id.0 as usize, index);
            let listed = ds.rifiuto_del_layer(layer.id).unwrap();
            assert_eq!(ds.righe_stimate(layer.id), None);
            assert_eq!(listed.capability_reason, Some(*reason));
            let error = ds.open_layer_reader(&richiesta(layer.id)).err().unwrap();
            assert_eq!(error.capability_reason, listed.capability_reason);
            assert!(!error.message.contains(name));
        }
        let mut reader = ds
            .open_layer_reader(&richiesta(id_del_layer(ds.as_ref(), "strade")))
            .unwrap();
        assert_eq!(reader.next_batch().unwrap().unwrap().num_rows(), 1);
    }
}

#[test]
fn r2_srs_obbligatori_non_sono_crs_risolti() {
    let conn = Connection::open_in_memory().unwrap();
    init_gpkg(&conn).unwrap();
    for id in [-1, 0] {
        let crs = crs_for(&conn, id).unwrap();
        assert!(crs.id.is_none());
        assert!(crs.definition.is_none());
    }
}

#[test]
fn native_layer_accessories_are_counted_without_payload() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE gpkg_contents(table_name TEXT,identifier TEXT,description TEXT);
        INSERT INTO gpkg_contents VALUES ('secret','private-id','private-description');
        CREATE TABLE gpkg_data_columns(table_name TEXT); INSERT INTO gpkg_data_columns VALUES ('secret');
        CREATE TABLE layer_styles(f_table_name TEXT); INSERT INTO layer_styles VALUES ('secret');
        CREATE TABLE gpkg_extensions(table_name TEXT); INSERT INTO gpkg_extensions VALUES ('secret');
        CREATE TABLE gpkg_metadata_reference(table_name TEXT); INSERT INTO gpkg_metadata_reference VALUES ('secret');").unwrap();
    let report = schema::native_layer_loss(&conn, "secret", 3, false).unwrap();
    assert_eq!(
        report.counts.get("native_layer_metadata_not_preserved"),
        Some(&3)
    );
    assert_eq!(report.counts.get("native_styles_not_preserved"), Some(&1));
    let examples = serde_json::to_string(&report.esempi_canonici().collect::<Vec<_>>()).unwrap();
    assert!(!examples.contains("secret"));
    assert!(!examples.contains("private"));
    assert!(report
        .esempi_canonici()
        .all(|e| e.posizione.layer_index == Some(3)));
}

#[test]
fn generated_primary_key_does_not_emit_unrepresented_autoincrement() {
    let schema = Schema::new(vec![Field::new("geometry", DataType::Binary, true)]);
    let ddl = schema::columns_ddl(&schema, 0).join(",");
    assert!(!ddl.contains("AUTOINCREMENT"));
    assert!(ddl.contains("INTEGER PRIMARY KEY"));
}

#[test]
fn generated_database_reads_without_sql_constraint_loss() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("generated.gpkg");
    let schema = Arc::new(Schema::new(vec![geometry_field("geom", "EPSG:4326")]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "layer".into(),
            contract: DataContract::from_schema(schema.clone()).unwrap(),
        }],
    };
    let batch = RecordBatch::try_new(
        schema,
        vec![Arc::new(BinaryArray::from(vec![None::<&[u8]>]))],
    )
    .unwrap();
    let mut writer = GpkgDriver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    writer.finish().unwrap();
    let dataset = GpkgDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    assert!(dataset.layers()[0]
        .contract
        .schema
        .metadata()
        .get("gpkg.schema_normalized")
        .is_none_or(|reasons| !reasons.split(',').any(|reason| reason == "constraints")));
    let loss = read_all_and_loss(dataset.as_ref());
    assert!(!loss.counts.contains_key(SCHEMA_NORMALIZED), "{loss:?}");
    assert!(
        !loss
            .counts
            .contains_key("native_layer_metadata_not_preserved"),
        "{loss:?}"
    );
}

#[test]
fn undefined_srs_layers_read_with_missing_crs_and_preserve_coordinates() {
    for id in [0_i32, -1] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("undefined.gpkg");
        gpkg_con_un_layer_features(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE gpkg_geometry_columns SET srs_id=?1", [id])
            .unwrap();
        conn.execute("UPDATE gpkg_contents SET srs_id=?1", [id])
            .unwrap();
        let mut blob: Vec<u8> = conn
            .query_row("SELECT geom FROM features", [], |r| r.get(0))
            .unwrap();
        blob[4..8].copy_from_slice(&id.to_le_bytes());
        conn.execute("UPDATE features SET geom=?1", [blob]).unwrap();
        drop(conn);
        let dataset = GpkgDriver
            .open(Source::Path(path.clone()), opzioni_lettura())
            .unwrap();
        let layer = &dataset.layers()[0];
        assert!(
            dataset.rifiuto_del_layer(layer.id).is_none(),
            "{:?}",
            dataset.rifiuto_del_layer(layer.id)
        );
        assert_eq!(
            layer.contract.geometry.as_ref().unwrap().crs,
            plenora_io_model::crs::CrsResolution::Missing
        );
        let mut reader = dataset.open_layer_reader(&richiesta(layer.id)).unwrap();
        let batch = reader.next_batch().unwrap().unwrap();
        assert_eq!(batch.num_rows(), 1);
        assert!(!batch.column(0).is_null(0));
        let assumed = GpkgDriver
            .open(
                Source::Path(path),
                opzioni_lettura().with_assume_crs("EPSG:3857"),
            )
            .unwrap();
        let layer = &assumed.layers()[0];
        assert!(assumed.rifiuto_del_layer(layer.id).is_none());
        assert_eq!(
            layer.contract.geometry.as_ref().unwrap().crs.id(),
            Some("EPSG:3857")
        );
        let mut reader = assumed.open_layer_reader(&richiesta(layer.id)).unwrap();
        assert_eq!(reader.next_batch().unwrap().unwrap().num_rows(), 1);
    }
}

#[test]
fn native_identifier_description_and_io_metadata_survive_two_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let mut path = dir.path().join("original.gpkg");
    gpkg_con_un_layer_features(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute("UPDATE gpkg_contents SET identifier='Identità distinta', description='Descrizione è completa'", []).unwrap();
    drop(conn);
    for iteration in 0..2 {
        let dataset = GpkgDriver
            .open(Source::Path(path.clone()), opzioni_lettura())
            .unwrap();
        let layer = &dataset.layers()[0];
        assert_eq!(
            layer.contract.schema.metadata()["gpkg.identifier"],
            "Identità distinta"
        );
        assert_eq!(
            layer.contract.schema.metadata()["gpkg.description"],
            "Descrizione è completa"
        );
        let loss = read_all_and_loss(dataset.as_ref());
        assert!(!loss.counts.contains_key(SCHEMA_NORMALIZED), "{loss:?}");
        assert!(
            !loss
                .counts
                .contains_key("native_layer_metadata_not_preserved"),
            "{loss:?}"
        );
        path = dir.path().join(format!("copy-{iteration}.gpkg"));
        let plan = WritePlan {
            layers: vec![WriteLayer {
                name: layer.name.clone(),
                contract: layer.contract.clone(),
            }],
        };
        let mut writer = GpkgDriver
            .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
            .unwrap();
        let mut reader = dataset.open_layer_reader(&richiesta(layer.id)).unwrap();
        while let Some(batch) = reader.next_batch().unwrap() {
            writer.write(&batch).unwrap();
        }
        writer.finish().unwrap();
    }
}

#[test]
fn column_permutation_is_reported_at_write_not_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reordered.gpkg");
    let schema = Arc::new(Schema::new(vec![
        Field::new("value", DataType::Int64, false),
        geometry_field("geom", "EPSG:4326"),
    ]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "features".into(),
            contract: DataContract::from_schema(schema.clone()).unwrap(),
        }],
    };
    let batch = RecordBatch::try_new(
        schema,
        vec![
            Arc::new(Int64Array::from(vec![17])),
            Arc::new(BinaryArray::from(vec![None::<&[u8]>])),
        ],
    )
    .unwrap();
    let mut writer = GpkgDriver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap();
    writer.write(&batch).unwrap();
    let published = writer.finish().unwrap();
    assert_eq!(published.loss.counts.get(SCHEMA_NORMALIZED), Some(&1));
    let dataset = GpkgDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    assert!(!read_all_and_loss(dataset.as_ref())
        .counts
        .contains_key(SCHEMA_NORMALIZED));
    let mut reader = dataset.open_layer_reader(&richiesta(LayerId(0))).unwrap();
    let batch = reader.next_batch().unwrap().unwrap();
    assert_eq!(
        batch
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0),
        17
    );
}

#[test]
fn righe_stimate_dall_indice_conservate_all_apertura() {
    use plenora_io_model::proposte::{FonteRighe, RigheStimate};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stima.gpkg");
    let schema = Arc::new(Schema::new(vec![geometry_field("geom", "EPSG:4326")]));
    let plan = WritePlan {
        layers: vec![WriteLayer {
            name: "punti\"citati".to_owned(),
            contract: DataContract::from_schema(schema).unwrap(),
        }],
    };
    GpkgDriver
        .create(Sink::Path(path.clone()), &plan, &opzioni_scrittura())
        .unwrap()
        .finish()
        .unwrap();
    let dataset = GpkgDriver
        .open(Source::Path(path.clone()), opzioni_lettura())
        .unwrap();
    assert_eq!(
        dataset.righe_stimate(LayerId(0)),
        Some(RigheStimate {
            rows: 0,
            source: FonteRighe::Index
        })
    );
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("INSERT INTO \"punti\"\"citati\" (geom) VALUES (NULL), (NULL)")
        .unwrap();
    drop(conn);
    assert_eq!(dataset.righe_stimate(LayerId(0)).unwrap().rows, 0);
    let dataset = GpkgDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    assert_eq!(
        dataset.righe_stimate(LayerId(0)),
        Some(RigheStimate {
            rows: 2,
            source: FonteRighe::Index
        })
    );
    assert_eq!(dataset.righe_stimate(LayerId(99)), None);
}

#[test]
fn inspect_e_streaming_contano_le_aperture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("aperto.gpkg");
    let conn = Connection::open(&path).unwrap();
    init_gpkg(&conn).unwrap();
    conn.execute_batch("CREATE TABLE prova (fid INTEGER PRIMARY KEY, geom BLOB); INSERT INTO gpkg_contents (table_name,data_type,identifier,srs_id) VALUES ('prova','features','prova',4326); INSERT INTO gpkg_geometry_columns VALUES ('prova','geom','POINT',4326,0,0);").unwrap();
    drop(conn);
    let dataset = GpkgDriver
        .open(Source::Path(path), opzioni_lettura())
        .unwrap();
    let count = || {
        APERTURE
            .lock()
            .unwrap()
            .iter()
            .filter(|p| {
                p.file_name().is_some_and(|n| dir.path().join(n).exists())
                    && p.parent().and_then(|p| p.canonicalize().ok())
                        == dir.path().canonicalize().ok()
            })
            .count()
    };
    assert_eq!(count(), 1);
    let mut reader = dataset
        .open_layer_reader(&plenora_io_core::ReadRequest {
            layer: dataset.layers()[0].id,
            projected_fields: None,
            projection_mode: plenora_io_core::ProjectionMode::BestEffort,
            pruning_predicate: None,
            spatial_pruning_hint: None,
            scope: plenora_io_core::ReadScope::Complete,
            batch_target: plenora_io_core::BatchTarget::default(),
            cancellation: plenora_io_model::CancellationToken::default(),
        })
        .unwrap();
    while reader.next_batch().unwrap().is_some() {}
    assert_eq!(count(), 2);
}

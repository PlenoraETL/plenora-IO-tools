//! Il riproduttore upstream: quale campo e' incoerente, dimostrato costruendolo.
//!
//! # Perche' serve un file sintetico
//!
//! Il seme del finding panica, ma il panico da solo non dimostra **quale**
//! incoerenza del formato lo causi: mostra un'indicizzazione fuori limite, e
//! una descrizione del file che non sia stata provata resta una supposizione.
//! Qui l'incoerenza si costruisce: si scrive un file **valido**, si verifica
//! che si legga, si altera **un solo campo**, e si verifica che quello basti.
//!
//! # Il campo
//!
//! `num_values` nell'header della data page. In `parquet-59.3.0`,
//! `ByteStreamSplitDecoder::get` ricava due quantita' da due fonti diverse:
//!
//! ```text
//! let stride = self.encoded_bytes.len() / type_size;      // byte EFFETTIVI
//! let num_values = buffer.len().min(self.values_left());  // da total_num_values, DICHIARATO
//! join_streams_const::<8>(&self.encoded_bytes, raw_out_bytes, stride, self.values_decoded)
//! ```
//!
//! e `join_streams_const` indicizza `sub_src[i + j * stride]` senza confrontare
//! l'indice con la lunghezza. Se il dichiarato eccede l'effettivo, il ciclo
//! chiede byte che non ci sono: `index out of bounds`.
//!
//! # Che cosa questo file non afferma
//!
//! Non afferma che il seme del finding abbia **esattamente** questa alterazione:
//! quel file viene da un fuzzer e puo' essere incoerente in piu' modi insieme.
//! Afferma che questa incoerenza, da sola, produce lo stesso panico nello stesso
//! punto -- che e' cio' che serve a una segnalazione upstream, e che il seme da
//! solo non poteva dimostrare.
//!
//! # Con `parquet` 60 e il fork
//!
//! Il difetto del decoder c'e' ancora, identico, in `parquet` 60.0.0 a monte.
//! Il fork che questo crate usa (`vendor/parquet`) lo chiude in due punti:
//!
//! * una pagina non dichiara piu' valori del suo column chunk (delta del fork
//!   `-eof` di plenora-data-tools): l'alterazione del solo header di pagina e'
//!   un errore prima del decoder;
//! * il decoder confronta i valori chiesti con i byte della pagina (delta di
//!   questo repository): l'alterazione **concorde** di header di pagina,
//!   metadati di colonna e righe, che il primo controllo non vede, e' un errore
//!   invece di un panico.
//!
//! Dalla base data-tools2 6492733 `BYTE_STREAM_SPLIT` e rifiutata come
//! codifica non qualificata, anche con dichiarazioni coerenti.
//!
//! Il riproduttore resta la descrizione del difetto a monte, che
//! `upstream/arrow-rs-byte-stream-split/` porta ad arrow-rs.

use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::arrow::ArrowWriter;
use parquet::basic::Encoding;
use parquet::file::properties::{WriterProperties, WriterVersion};

use arrow_array::{ArrayRef, Float64Array, RecordBatch};
use arrow_schema::{DataType, Field, Schema};
use std::sync::Arc;

/// Un Parquet valido: una colonna `DOUBLE`, codifica `BYTE_STREAM_SPLIT`.
fn parquet_valido(valori: &[f64]) -> Vec<u8> {
    let schema = Arc::new(Schema::new(vec![Field::new("x", DataType::Float64, false)]));
    let colonna: ArrayRef = Arc::new(Float64Array::from(valori.to_vec()));
    let batch =
        RecordBatch::try_new(Arc::clone(&schema), vec![colonna]).expect("il batch si costruisce");

    // `WriterVersion::PARQUET_2_0` e' necessaria: BYTE_STREAM_SPLIT non e'
    // ammessa dalla v1, e il writer ricadrebbe su un'altra codifica -- il che
    // renderebbe il riproduttore un file che non esercita il decoder.
    let proprieta = WriterProperties::builder()
        .set_writer_version(WriterVersion::PARQUET_2_0)
        .set_dictionary_enabled(false)
        .set_encoding(Encoding::BYTE_STREAM_SPLIT)
        .build();

    let mut byte = Vec::new();
    let mut scrittore =
        ArrowWriter::try_new(&mut byte, schema, Some(proprieta)).expect("il writer si costruisce");
    scrittore.write(&batch).expect("la scrittura riesce");
    scrittore.close().expect("la chiusura riesce");
    byte
}

/// Lo stesso file, ma `GeoParquet`: una colonna `geometry` di punti WKB e il
/// metadato `geo`, perche' il driver lo apra e la lettura arrivi alle pagine.
///
/// `x` resta la prima colonna, quindi i primi `num_values` dell'header di
/// pagina e dei metadati di colonna sono i suoi.
fn geoparquet_valido(valori: &[f64]) -> Vec<u8> {
    geoparquet_con_codifiche(valori, Encoding::BYTE_STREAM_SPLIT, Encoding::PLAIN)
}

fn geoparquet_con_codifiche(valori: &[f64], numeri: Encoding, geometria: Encoding) -> Vec<u8> {
    use arrow_array::BinaryArray;
    use parquet::file::metadata::KeyValue;
    use parquet::schema::types::ColumnPath;

    let schema = Arc::new(Schema::new(vec![
        Field::new("x", DataType::Float64, false),
        Field::new("geometry", DataType::Binary, false),
    ]));
    let punti: Vec<Vec<u8>> = valori
        .iter()
        .map(|v| {
            let mut wkb = vec![1_u8, 1, 0, 0, 0];
            wkb.extend_from_slice(&v.to_le_bytes());
            wkb.extend_from_slice(&v.to_le_bytes());
            wkb
        })
        .collect();
    let colonne: Vec<ArrayRef> = vec![
        Arc::new(Float64Array::from(valori.to_vec())),
        Arc::new(BinaryArray::from_iter_values(punti.iter())),
    ];
    let batch = RecordBatch::try_new(Arc::clone(&schema), colonne).expect("il batch si costruisce");
    let geo = r#"{"version":"1.1.0","primary_column":"geometry","columns":{"geometry":{"encoding":"WKB","geometry_types":["Point"]}}}"#;
    let proprieta = WriterProperties::builder()
        .set_writer_version(WriterVersion::PARQUET_2_0)
        .set_dictionary_enabled(false)
        .set_column_encoding(ColumnPath::from("x"), numeri)
        .set_column_encoding(ColumnPath::from("geometry"), geometria)
        .set_key_value_metadata(Some(vec![KeyValue::new("geo".to_owned(), geo.to_owned())]))
        .build();

    let mut byte = Vec::new();
    let mut scrittore =
        ArrowWriter::try_new(&mut byte, schema, Some(proprieta)).expect("il writer si costruisce");
    scrittore.write(&batch).expect("la scrittura riesce");
    scrittore.close().expect("la chiusura riesce");
    byte
}

/// File validi scritti dal writer, senza alterazioni: il rifiuto restringe
/// la compatibilita', anche quando geometria e conteggi sono corretti.
#[test]
fn il_driver_rifiuta_delta_valido_con_errore_tipizzato() {
    verifica_codifica_al_confine(Encoding::PLAIN, Encoding::DELTA_LENGTH_BYTE_ARRAY);
}

#[test]
fn il_driver_rifiuta_byte_stream_split_valido_con_errore_tipizzato() {
    verifica_codifica_al_confine(Encoding::BYTE_STREAM_SPLIT, Encoding::PLAIN);
}

fn verifica_codifica_al_confine(numeri: Encoding, geometria: Encoding) {
    use plenora_io_core::FormatDriver as _;

    let valori = [12345.5, 67890.5];
    let leggi = |byte: &[u8]| {
        let file = tempfile::NamedTempFile::new().expect("file temporaneo");
        std::fs::write(file.path(), byte).expect("scrittura fixture");
        // La barriera del test distingue un panico da un Err di prodotto.
        std::panic::catch_unwind(|| {
            let aperto = driver_geoparquet::GeoParquetDriver.open(
                plenora_io_core::Source::Path(file.path().to_path_buf()),
                opzioni_lettura(),
            )?;
            let mut lettore = aperto.open_layer_reader(&richiesta())?;
            let mut righe = 0;
            while let Some(batch) = lettore.next_batch()? {
                righe += batch.num_rows();
            }
            Ok::<usize, plenora_io_model::PlenoraIoError>(righe)
        })
        .expect("nessun panico al confine del driver")
    };
    let plain = geoparquet_con_codifiche(&valori, Encoding::PLAIN, Encoding::PLAIN);
    assert_eq!(leggi(&plain).expect("controprova PLAIN leggibile"), 2);
    let byte = geoparquet_con_codifiche(&valori, numeri, geometria);
    // Dimostra che il writer ha esercitato il rifiuto della codifica,
    // anziche' ricadere su PLAIN o produrre un altro errore strutturale.
    match legge(&byte) {
        Esito::Errore(messaggio) => {
            assert!(messaggio.contains(parquet::basic::ENCODING_NOT_QUALIFIED));
        }
        altro => panic!("atteso rifiuto della codifica: {altro:?}"),
    }
    let errore = leggi(&byte).expect_err("non deve restituire righe o un risultato vuoto");
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::DataMapping
    );
    assert_eq!(errore.phase, plenora_io_model::ErrorPhase::Read);
    assert_eq!(errore.retry, plenora_io_model::RetryDisposition::Never);
    assert_eq!(errore.remote_effect, plenora_io_model::RemoteEffect::None);
    assert_eq!(
        errore,
        plenora_io_model::PlenoraIoError::formato_redatto(
            "geoparquet",
            &plenora_io_model::PublicMessage::Curated("batch Parquet non leggibile"),
        )
    );
}

/// Come e' finita una lettura: tre esiti, e non due.
///
/// Un `Err` del decoder e un panico sono guasti diversi -- il primo e' il
/// contratto, il secondo e' il difetto -- e le prove li devono distinguere
/// senza cercare un testo: un `expect` sull'`Err` lo trasformerebbe in un
/// panico, e la prova non saprebbe piu' quale dei due ha visto.
#[derive(Debug)]
enum Esito {
    Letto(usize),
    Errore(String),
    Panico(String),
}

fn legge(byte: &[u8]) -> Esito {
    // Si passa per un file invece che per un buffer: `bytes::Bytes` non e' fra
    // le dipendenze dichiarate di questo crate, e un file e' anche il modo in
    // cui un consumatore riproduce il caso.
    let temporanea = tempfile::NamedTempFile::new().expect("file temporaneo");
    std::fs::write(temporanea.path(), byte).expect("il file si scrive");
    let percorso = temporanea.path().to_path_buf();
    // `catch_unwind` racchiude solo `parquet`; ogni `Err` che restituisce resta
    // un `Err` dentro il risultato, senza passare da un panico.
    let esito = std::panic::catch_unwind(move || -> Result<usize, String> {
        let file = std::fs::File::open(&percorso).map_err(|e| e.to_string())?;
        let lettore = ParquetRecordBatchReaderBuilder::try_new(file)
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|e| e.to_string())?;
        let mut righe = 0;
        for batch in lettore {
            righe += batch.map_err(|e| e.to_string())?.num_rows();
        }
        Ok(righe)
    });
    match esito {
        Ok(Ok(righe)) => Esito::Letto(righe),
        Ok(Err(errore)) => Esito::Errore(errore),
        Err(carico) => Esito::Panico(
            carico
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| carico.downcast_ref::<&str>().copied())
                // Motivo fallback: Payload non testuale: la diagnosi segnala che il testo non e disponibile.
                .unwrap_or("(payload non testuale)")
                .to_owned(),
        ),
    }
}

/// Dalla base 6492733 anche un `BYTE_STREAM_SPLIT` valido e non qualificato.
/// Il riproduttore upstream resta in upstream/arrow-rs-byte-stream-split.
#[test]
fn il_file_valido_con_byte_stream_split_e_non_qualificato() {
    let valori: Vec<f64> = (0..8).map(|i| f64::from(i) + 0.5).collect();
    match legge(&parquet_valido(&valori)) {
        Esito::Errore(messaggio) => {
            assert!(messaggio.contains(parquet::basic::ENCODING_NOT_QUALIFIED));
        }
        altro => panic!("atteso rifiuto esplicito: {altro:?}"),
    }
}

/// Il file con `num_values` gonfiato nell'header di pagina, e lo stesso con le
/// dichiarazioni concordi: header di pagina, metadati di colonna e righe.
fn parquet_con_num_values_gonfiato() -> (Vec<u8>, Vec<u8>) {
    let valori: Vec<f64> = (0..8).map(|i| f64::from(i) + 0.5).collect();
    let originale = parquet_valido(&valori);
    let (solo_pagina, concordi) = gonfia(&originale, valori.len());
    (solo_pagina, concordi)
}

/// Le due alterazioni di un file con `quanti` valori, in un byte ciascuna.
///
/// Nell'header di pagina `num_values` e' un i32 (campo 1, intestazione 0x15);
/// nel footer `num_values` dei metadati di colonna e `num_rows` sono i64 dopo
/// un campo contiguo (intestazione 0x16). Otto valori: la pagina porta 64 byte,
/// quindi `stride` vale 8; dichiararne 63 -- il massimo che lo zigzag esprime
/// in **un** byte, cosi' nessun offset del file si sposta -- fa chiedere al
/// decoder l'indice 118 su 64 byte.
fn gonfia(originale: &[u8], quanti: usize) -> (Vec<u8>, Vec<u8>) {
    let inizio_footer = inizio_del_footer(originale);
    let pagina: Vec<usize> = siti_di_num_values(originale, quanti)
        .into_iter()
        .filter(|s| *s < inizio_footer)
        .collect();
    let footer: Vec<usize> = siti_con_intestazione(originale, 0x16, quanti)
        .into_iter()
        .filter(|s| *s >= inizio_footer)
        .collect();
    assert!(
        !pagina.is_empty() && !footer.is_empty(),
        "servono un `num_values` nell'header di pagina e uno nel footer: il \
         layout del writer e' cambiato, e il riproduttore va rifatto"
    );
    let mut solo_pagina = originale.to_vec();
    let mut concordi = originale.to_vec();
    for sito in &pagina {
        solo_pagina[sito + 1] = varint_zigzag(63)[0];
        concordi[sito + 1] = varint_zigzag(63)[0];
    }
    for sito in &footer {
        concordi[sito + 1] = varint_zigzag(63)[0];
    }
    (solo_pagina, concordi)
}

/// Gonfiare il solo header di pagina e' un errore, non un panico: una pagina
/// non dichiara piu' valori del suo column chunk.
#[test]
fn num_values_della_sola_pagina_oltre_il_chunk_e_un_errore() {
    let (solo_pagina, _) = parquet_con_num_values_gonfiato();
    match legge(&solo_pagina) {
        Esito::Panico(messaggio) => panic!("il decoder ha panicato: {messaggio}"),
        Esito::Errore(messaggio) => {
            assert!(
                messaggio.contains("page value count exceeds the column chunk value count"),
                "il rifiuto atteso e' quello del fork sul conteggio della pagina: {messaggio}"
            );
        }
        Esito::Letto(righe) => panic!("il file alterato si legge, {righe} righe"),
    }
}

/// Con le dichiarazioni concordi il decoder `BYTE_STREAM_SPLIT` di `parquet`
/// 60.0.0 a monte panica (`index out of bounds`); quello del fork restituisce
/// un errore.
#[test]
fn num_values_concordi_sono_rifiutati_come_codifica_non_qualificata() {
    let (_, concordi) = parquet_con_num_values_gonfiato();
    match legge(&concordi) {
        Esito::Panico(messaggio) => panic!(
            "il decoder ha panicato: il controllo del fork sui byte della \
             pagina non c'e' piu'. {messaggio}"
        ),
        Esito::Errore(messaggio) => {
            assert!(
                messaggio.contains(parquet::basic::ENCODING_NOT_QUALIFIED),
                "il rifiuto atteso e' quello del decoder del fork: {messaggio}"
            );
        }
        Esito::Letto(righe) => panic!("il file alterato si legge, {righe} righe"),
    }
}

/// Lo stesso caso dal driver: un errore tipizzato con i quattro assi.
///
/// Non e' piu' la barriera a produrlo -- il decoder non panica -- e il
/// messaggio non nomina un panico: la barriera ha le sue prove in
/// `plenora-io-core`.
#[test]
fn il_driver_rifiuta_le_dichiarazioni_concordi_con_un_errore_tipizzato() {
    use plenora_io_core::FormatDriver as _;

    let valori: Vec<f64> = (0..8).map(|i| f64::from(i) + 0.5).collect();
    let (_, concordi) = gonfia(&geoparquet_valido(&valori), valori.len());
    let temporanea = tempfile::NamedTempFile::new().expect("file temporaneo");
    std::fs::write(temporanea.path(), &concordi).expect("il file si scrive");
    let percorso = temporanea.path().to_path_buf();

    // `catch_unwind` qui e' dello strumento, non del prodotto.
    let esito = std::panic::catch_unwind(move || {
        let aperto = driver_geoparquet::GeoParquetDriver
            .open(plenora_io_core::Source::Path(percorso), opzioni_lettura())?;
        let mut lettore = aperto.open_layer_reader(&richiesta())?;
        let mut batch = 0_usize;
        while lettore.next_batch()?.is_some() {
            batch += 1;
            assert!(batch < 1024, "il file e' piccolo: non deve ciclare");
        }
        Ok::<usize, plenora_io_model::PlenoraIoError>(batch)
    });

    let errore = match esito {
        Err(carico) => std::panic::resume_unwind(carico),
        Ok(Ok(batch)) => panic!("la lettura ha restituito {batch} batch senza errore"),
        Ok(Err(errore)) => errore,
    };
    assert_eq!(errore.phase, plenora_io_model::ErrorPhase::Read, "{errore}");
    assert_eq!(
        errore.category,
        plenora_io_model::ErrorCategory::DataMapping,
        "{errore}"
    );
    assert_eq!(
        errore.retry,
        plenora_io_model::RetryDisposition::Never,
        "{errore}"
    );
    assert!(
        !errore.to_string().contains("panico"),
        "il decoder del fork non deve panicare: {errore}"
    );
}

/// Le opzioni di lettura non hanno un `default`: i budget si dichiarano.
fn opzioni_lettura() -> plenora_io_core::ReadOptions {
    match plenora_io_model::budget::PipelineBudget::builder().build() {
        Ok(bundle) => plenora_io_core::ReadOptions::from_read_parts(bundle.into_read_parts()),
        Err(errore) => unreachable!("bundle di prova non costruibile: {errore:?}"),
    }
}

/// La richiesta minima: il panico non dipende da cosa si chiede.
fn richiesta() -> plenora_io_core::request::ReadRequest {
    use plenora_io_core::request::{BatchTarget, ProjectionMode, ReadRequest, ReadScope};
    ReadRequest {
        layer: plenora_io_model::contract::LayerId(0),
        projected_fields: None,
        projection_mode: ProjectionMode::BestEffort,
        pruning_predicate: None,
        spatial_pruning_hint: None,
        scope: ReadScope::default(),
        batch_target: BatchTarget::default(),
        cancellation: plenora_io_model::CancellationToken::default(),
    }
}

/// L'inizio del footer, dichiarato dal file: quattro byte prima del magic finale.
fn inizio_del_footer(byte: &[u8]) -> usize {
    let lunghezza = u32::from_le_bytes([
        byte[byte.len() - 8],
        byte[byte.len() - 7],
        byte[byte.len() - 6],
        byte[byte.len() - 5],
    ]);
    // `u32` in `usize` non perde nulla sui bersagli supportati, e scriverlo
    // con `try_from` invece che con `as` lo rende una conversione dichiarata.
    //
    // `expect` e non `unwrap_or`: il ripiego era `usize::MAX`, che non produce
    // un offset sbagliato in silenzio -- la sottrazione andrebbe sotto zero --
    // ma nemmeno dice che cosa si stava assumendo. Un bersaglio a 16 bit lo
    // farebbe fallire qui, con la ragione scritta.
    byte.len()
        - 8
        - usize::try_from(lunghezza).expect("un u32 sta in usize sui bersagli supportati")
}

/// Gli offset dove compare `0x15` seguito dal varint del valore atteso.
///
/// `0x15` e' l'intestazione di campo del thrift compatto per «delta 1, tipo
/// i32», e `num_values` e' il campo 1 sia di `DataPageHeader` sia di
/// `DataPageHeaderV2`. Comparirne piu' di uno e' la norma, e per questo si
/// provano tutti.
fn siti_di_num_values(byte: &[u8], atteso: usize) -> Vec<usize> {
    siti_con_intestazione(byte, 0x15, atteso)
}

/// Gli offset dove compare l'intestazione di campo indicata seguita dal varint
/// del valore atteso, quando il varint sta in un byte.
fn siti_con_intestazione(byte: &[u8], intestazione: u8, atteso: usize) -> Vec<usize> {
    let Ok(atteso) = i64::try_from(atteso) else {
        return Vec::new();
    };
    let cercato = varint_zigzag(atteso);
    if cercato.len() != 1 {
        return Vec::new();
    }
    (0..byte.len().saturating_sub(1))
        .filter(|i| byte[*i] == intestazione && byte[i + 1] == cercato[0])
        .collect()
}

/// Varint zigzag del thrift compatto.
fn varint_zigzag(valore: i64) -> Vec<u8> {
    // Zigzag: i negativi si intrecciano ai positivi, e il risultato si legge
    // come senza segno. `cast_unsigned` lo dice invece di lasciarlo a un `as`.
    let mut n = ((valore << 1) ^ (valore >> 63)).cast_unsigned();
    let mut fuori = Vec::new();
    loop {
        // La maschera tiene il valore sotto 128, quindi la conversione non
        // puo' fallire. Il ripiego a zero, se mai scattasse, corromperebbe il
        // varint in silenzio: `expect` dice l'invariante invece di coprirlo.
        let sette = u8::try_from(n & 0x7F).expect("la maschera 0x7F tiene il valore sotto 128");
        if n < 0x80 {
            fuori.push(sette);
            return fuori;
        }
        fuori.push(sette | 0x80);
        n >>= 7;
    }
}

/// Attributi validi in PLAIN: la restrizione riguarda la rappresentazione Arrow.
fn geoparquet_con_attributo(attributo: ArrayRef, senza_schema_arrow: bool) -> Vec<u8> {
    use arrow_array::BinaryArray;
    use parquet::arrow::arrow_writer::ArrowWriterOptions;
    use parquet::file::metadata::KeyValue;

    let schema = Arc::new(Schema::new(vec![
        Field::new("attributo_riservato", attributo.data_type().clone(), false),
        Field::new("geometry", DataType::Binary, false),
    ]));
    let mut punto = vec![1_u8, 1, 0, 0, 0];
    punto.extend_from_slice(&12345.5_f64.to_le_bytes());
    punto.extend_from_slice(&67890.5_f64.to_le_bytes());
    let geometria = BinaryArray::from_iter_values(std::iter::repeat_n(&punto, attributo.len()));
    let batch = RecordBatch::try_new(Arc::clone(&schema), vec![attributo, Arc::new(geometria)])
        .expect("batch con geometria valida");
    let geo = r#"{"version":"1.1.0","primary_column":"geometry","columns":{"geometry":{"encoding":"WKB","geometry_types":["Point"]}}}"#;
    let proprieta = WriterProperties::builder()
        .set_dictionary_enabled(false)
        .set_encoding(Encoding::PLAIN)
        .set_key_value_metadata(Some(vec![KeyValue::new("geo".to_owned(), geo.to_owned())]))
        .build();
    let opzioni = ArrowWriterOptions::new()
        .with_properties(proprieta)
        .with_skip_arrow_metadata(senza_schema_arrow);
    let mut byte = Vec::new();
    let mut writer = ArrowWriter::try_new_with_options(&mut byte, schema, opzioni).expect("writer");
    writer.write(&batch).expect("attributi scrivibili");
    writer.close().expect("chiusura");
    byte
}

fn verifica_attributo_al_confine(byte: &[u8], rifiuto: Option<(&str, &'static str)>) {
    use plenora_io_core::FormatDriver as _;

    if let Some((diagnostica, _)) = rifiuto {
        match legge(byte) {
            Esito::Errore(messaggio) => assert!(messaggio.contains(diagnostica), "{messaggio}"),
            altro => panic!("atteso rifiuto del tipo: {altro:?}"),
        }
    }
    let file = tempfile::NamedTempFile::new().expect("file temporaneo");
    std::fs::write(file.path(), byte).expect("fixture");
    let mut righe = 0;
    let esito = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let aperto = driver_geoparquet::GeoParquetDriver.open(
            plenora_io_core::Source::Path(file.path().to_path_buf()),
            opzioni_lettura(),
        )?;
        let mut reader = aperto.open_layer_reader(&richiesta())?;
        while let Some(batch) = reader.next_batch()? {
            righe += batch.num_rows();
        }
        Ok::<(), plenora_io_model::PlenoraIoError>(())
    }))
    .expect("nessun panico");
    if let Some((_, pubblico)) = rifiuto {
        let errore = esito.expect_err("nessun successo vuoto o troncato");
        assert_eq!(righe, 0, "nessun batch prima del rifiuto");
        assert_eq!(
            errore.category,
            plenora_io_model::ErrorCategory::DataMapping
        );
        assert_eq!(errore.phase, plenora_io_model::ErrorPhase::Read);
        assert_eq!(errore.retry, plenora_io_model::RetryDisposition::Never);
        assert_eq!(errore.remote_effect, plenora_io_model::RemoteEffect::None);
        assert_eq!(
            errore,
            plenora_io_model::PlenoraIoError::formato_redatto(
                "geoparquet",
                &plenora_io_model::PublicMessage::Curated(pubblico),
            )
        );
    } else {
        esito.expect("controprova leggibile");
        assert_eq!(righe, 2);
    }
}

#[test]
fn dictionary_flba_plain_e_rifiutato_al_confine() {
    use arrow_array::{types::Int8Type, DictionaryArray, FixedSizeBinaryArray, Int8Array};
    let valori: ArrayRef = Arc::new(
        FixedSizeBinaryArray::try_from_iter([b"segreto1", b"segreto2"].into_iter()).expect("FLBA"),
    );
    let dizionario: ArrayRef = Arc::new(
        DictionaryArray::<Int8Type>::try_new(Int8Array::from(vec![0, 1]), Arc::clone(&valori))
            .expect("dizionario"),
    );
    verifica_attributo_al_confine(&geoparquet_con_attributo(valori, false), None);
    verifica_attributo_al_confine(
        &geoparquet_con_attributo(dizionario, false),
        Some((
            parquet::basic::FLBA_AS_DICTIONARY,
            "lettura Parquet fallita",
        )),
    );
}

#[test]
fn interval_plain_senza_schema_arrow_rifiuta_mesi_e_overflow() {
    use arrow_array::types::IntervalDayTimeType;
    use arrow_array::{IntervalDayTimeArray, IntervalYearMonthArray};
    let zero: ArrayRef = Arc::new(IntervalYearMonthArray::from(vec![0, 0]));
    verifica_attributo_al_confine(&geoparquet_con_attributo(zero, true), None);
    let mesi: ArrayRef = Arc::new(IntervalYearMonthArray::from(vec![0, 12345]));
    verifica_attributo_al_confine(&geoparquet_con_attributo(Arc::clone(&mesi), false), None);
    verifica_attributo_al_confine(
        &geoparquet_con_attributo(mesi, true),
        Some((
            parquet::basic::INTERVAL_NOT_AS_DECLARED,
            "batch Parquet non leggibile",
        )),
    );
    // Il writer conserva i bit: i32::MIN e' il valore Parquet unsigned 2^31.
    for (giorni, millisecondi) in [(i32::MIN, 0), (0, i32::MIN)] {
        let valori: ArrayRef = Arc::new(IntervalDayTimeArray::from(vec![
            IntervalDayTimeType::make_value(0, 0),
            IntervalDayTimeType::make_value(giorni, millisecondi),
        ]));
        verifica_attributo_al_confine(
            &geoparquet_con_attributo(valori, true),
            Some((
                parquet::basic::INTERVAL_OUT_OF_RANGE,
                "batch Parquet non leggibile",
            )),
        );
    }
}

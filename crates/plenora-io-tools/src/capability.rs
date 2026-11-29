//! Il documento capability e quello del catalogo: che cosa questo binario espone.
//!
//! Estratto da `lib.rs` per M1. Il gruppo aveva **un solo** riferimento in
//! entrata dai comandi -- `catalog_document_con` -- e nessuno in uscita verso
//! di loro: e' il confine piu' netto del file, e separarlo rende visibile una
//! dipendenza che prima era una chiamata fra vicini.
//!
//! Lo spostamento e' meccanico. Nessuna firma cambia, nessun ordine di
//! operazioni cambia, e `capabilities_document` resta raggiungibile dove era --
//! `lib.rs` lo riesporta.

use serde_json::{json, Value};

use plenora_io_core::DriverRegistry;
use plenora_io_model::PublicMessage;

use crate::busta;
use crate::runtime::{DescrittoreRuntime, OPERAZIONI};
use crate::{usage_err, COMPONENTE, FLAG_FORMATO, FORMATO_JSON};

/// Descrive le operazioni e le superfici realmente disponibili nell’artefatto, dichiarando
/// unavailable con ragione le operazioni richieste ma assenti.
///
/// Formati, opzioni e capability dei
/// driver appartengono esclusivamente a io.catalog, anche per le differenze fra build base e
/// GDAL.
fn operazione_esposta(op: &DescrittoreRuntime) -> Value {
    json!({
        "id": op.operazione,
        "version": op.versione,
        "status": "available",
        "surfaces": ["cli", "rust"],
        "input": { "contract": op.contratto_ingresso, "content_types": ["application/json"] },
        "output": { "contract": op.contratto_uscita, "content_types": ["application/json"] },
        "side_effect": op.effetto,
        "controls": {
            "cancellation": op.controlli,
            "deadline": op.controlli,
            "idempotency_key": false,
        },
    })
}

/// Il descrittore di `io.read`, che non passa da `operazione_esposta`.
///
/// E' l'unica operazione disponibile la cui uscita non e' JSON, e l'unica
/// che dichiari attributi: sta in una funzione sua perche' e' cresciuta
/// abbastanza da non stare comoda dentro il documento che la contiene.
fn descrittore_di_read() -> Value {
    // `io.read` consegna, e la sua uscita non e' JSON: e' l'unica
    // operazione disponibile che produce Arrow, ed e' la ragione per
    // cui non passa da `operazione_esposta`.
    //
    // `side_effect` e' `local` e non `none`: con `--output` scrive un
    // file, e un effetto che il documento tacesse sarebbe un effetto
    // che chi orchestra non si aspetta. La forma senza consegna non
    // scrive niente, ma il descrittore dichiara il **massimo** rischio,
    // non quello del caso migliore.
    json!({
        "id": OPERAZIONI[3].operazione,
        "version": OPERAZIONI[3].versione,
        "status": "available",
        "surfaces": ["cli", "rust"],
        "input": {
            "contract": OPERAZIONI[3].contratto_ingresso,
            "content_types": ["application/json"],
        },
        "output": {
            "contract": OPERAZIONI[3].contratto_uscita,
            // Le due serializzazioni che Arrow IPC registra, e che
            // questa superficie ora produce entrambe. L'ordine segue
            // il catalogo comune; il default resta il contenitore, e
            // il flusso si chiede con `--out-opt serialization=stream`.
            "content_types": [
                "application/vnd.apache.arrow.stream",
                "application/vnd.apache.arrow.file",
            ],
            // Niente `interchange_contracts`, e non per omissione: il
            // catalogo comune lo porta nelle voci delle operazioni, ma il
            // payload di `capabilities-v2` e' chiuso (`contract` e
            // `content_types`, `additionalProperties: false`), e un
            // documento che lo aggiungeva era invalido contro lo schema
            // che dichiara. Il contratto d'interscambio di `io.read` e'
            // quello del catalogo, che il documento non deve duplicare;
            // e i byte lo rispettano, come provano le sonde di
            // `metadati_arrow.rs`.
        },
        "side_effect": "local",
        "controls": {
            "cancellation": true,
            "deadline": true,
            "idempotency_key": false,
        },
        "attributes": {
            "materialization": "bounded",
            "delivery": "operation_atomic",
            "nota": "diagnostica opaca (CAP-013): la selezione si fa sui content type, non su queste chiavi. `materialization: bounded` e' la dichiarazione che ARROW-011 ammette esplicitamente («unless the operation descriptor explicitly declares bounded materialization»), ed e' la forma in cui questa superficie soddisfa quel requisito ora che annuncia anche lo stream. `delivery: operation_atomic` dice quando il primo batch diventa visibile, ed e' vero per tutti e dieci i driver: se una violazione emerge in un punto qualsiasi della sorgente l'operazione e' rifiutata come blocco unico. Le due cose rispondono a domande diverse, e produrre un flusso non cambia la seconda: i byte si scrivono per intero nello staging e la pubblicazione resta l'ultima operazione. Quale delle due serializzazioni esca lo sceglie l'opzione di formato `serialization` del driver IPC, che `io.catalog` pubblica."
        },
    })
}

/// Un'operazione che il catalogo comune pretende e che questo binario non serve.
///
/// # Perche' e' sparita, e perche' la regola resta
///
/// C'era `operazione_assente`, e la usava `io.write`. Con `io.write`
/// implementata tutte e sei le operazioni del catalogo sono `available`, e una
/// funzione che nessuno chiama e' codice che nessuno prova: il lint la boccia,
/// e ha ragione.
///
/// La regola che quella funzione serviva non e' sparita con lei, ed e' del
/// profilo: un artefatto rilasciato **puo'** omettere un'operazione che non fa
/// parte di quell'artefatto, ma **non deve** annunciarla disponibile. Il giorno
/// in cui una build parziale -- senza un driver, senza una feature -- non
/// servisse una delle sei, il documento dovra' dichiararla `unavailable` con la
/// ragione, non tacerla e non dirla disponibile. La forma sta in questo
/// commento e in `git log`, che e' dove va tenuto cio' che non ha chiamanti.
#[must_use]
pub fn capabilities_document() -> Value {
    json!({
        "schema_version": 2,
        "component": COMPONENTE,
        "component_version": env!("CARGO_PKG_VERSION"),
        "interfaces": [
            {
                "kind": "cli",
                "contract": "plenora-cli-v2",
                "version": busta::PROTOCOLLO,
                "artifact": "plenora-io",
            },
            // La superficie Rust, che dalla 4.0.0 esiste davvero. CAP-007
            // pretende che ogni superficie dichiarata da un'operazione sia
            // anche fra le interfacce dell'artefatto: dichiarare `rust` sulle
            // operazioni e tacerlo qui e' esattamente cio' che il verificatore
            // ha respinto, e aveva ragione -- un consumatore avrebbe letto una
            // superficie senza il contratto che la descrive.
            //
            // Il contratto e' **nostro**: SURFACE-BINDINGS-1.0 §2 non
            // prescrive nomi Rust e chiede invece che ogni componente pubblichi
            // una mappatura versionata da operazione a export pubblico. Quella
            // mappatura e' `contracts/superficie-rust.json`, e questo e' il suo
            // identificatore.
            {
                "kind": "rust",
                "contract": "plenora-io-rust-v1",
                "version": 1,
                "artifact": "plenora-io-tools",
            }
        ],
        "operations": [
            operazione_esposta(&OPERAZIONI[0]),
            operazione_esposta(&OPERAZIONI[1]),
            operazione_esposta(&OPERAZIONI[2]),
            descrittore_di_read(),
            // `io.write` accetta un dataset Arrow e ne pubblica uno esterno,
            // quindi i content type d'ingresso sono due: il documento dei
            // parametri e il payload. Su questa superficie il payload arriva
            // come **file** e non come stream, per la ragione speculare a
            // quella di `io.read`: CLI-2.0 §4 riserva stdout alla busta, e
            // stdin a un solo documento non basta a portare i due.
            json!({
                "id": OPERAZIONI[4].operazione,
                "version": OPERAZIONI[4].versione,
                "status": "available",
                "surfaces": ["cli", "rust"],
                "input": {
                    "contract": OPERAZIONI[4].contratto_ingresso,
                    "content_types": [
                        "application/json",
                        // Il payload arriva in una delle due serializzazioni, e
                        // quale sia lo dicono i suoi byte -- non il nome del
                        // file. `io.write` le legge entrambe.
                        "application/vnd.apache.arrow.stream",
                        "application/vnd.apache.arrow.file",
                    ],
                    // Niente `interchange_contracts`: vedi `descrittore_di_read`.
                },
                "output": {
                    "contract": OPERAZIONI[4].contratto_uscita,
                    "content_types": ["application/json"],
                },
                "side_effect": "local",
                "controls": {
                    "cancellation": true,
                    "deadline": true,
                    "idempotency_key": false,
                },
            }),
            operazione_esposta(&OPERAZIONI[5]),
        ],
    })
}

/// `capabilities` accetta soltanto il selettore esplicito del modo macchina.
pub fn parse_capabilities(argomenti: &[String]) -> Result<(), (i32, Value)> {
    match argomenti {
        [] => Ok(()),
        [uno, due] if uno == FLAG_FORMATO && due == FORMATO_JSON => Ok(()),
        _ => Err(usage_err(&PublicMessage::Curated(
            "capabilities non prende argomenti, salvo --format json",
        ))),
    }
}

pub fn driver_registry() -> DriverRegistry {
    crate::DriverRegistry::predefinito().into_inner()
}

pub fn catalog_document_con(filegdb_available: bool) -> Value {
    let registry = driver_registry();
    let drivers = registry
        .descriptors()
        .into_iter()
        .map(|descriptor| {
            // Motivo fallback: Serializzazione o diagnostica non disponibile: rappresenta esplicitamente l assenza.
            let mut document = serde_json::to_value(descriptor).unwrap_or(Value::Null);
            let is_filegdb = descriptor.id() == "filegdb";
            if let Some(fields) = document.as_object_mut() {
                fields.insert(
                        "geometry_cardinality".to_owned(),
                        Value::String(
                            if plenora_io_core::geometry_cardinality::supports_multiple(
                                descriptor.id(),
                            ) {
                                "multiple"
                            } else {
                                "single"
                            }
                            .to_owned(),
                        ),
                    );
                // IO-CAT-001: tutti i sink restringono i tipi geometrici.
                fields.insert(
                    "requires_declared_geometry_types".to_owned(),
                    Value::Bool(true),
                );
                fields.insert(
                    "available".to_owned(),
                    Value::Bool(!is_filegdb || filegdb_available),
                );
                fields.insert(
                    "required_feature".to_owned(),
                    if is_filegdb {
                        Value::String("gdal-backend".to_owned())
                    } else {
                        Value::Null
                    },
                );
            }
            document
        })
        .collect::<Vec<_>>();
    json!({

        "determinism": "byte_for_byte",
        "drivers": drivers,
    })
}

/// `catalog` accetta soltanto il selettore esplicito del modo macchina.
///
/// Ogni altro argomento e sconosciuto e viene rifiutato.
pub fn parse_catalog(argomenti: &[String]) -> Result<(), (i32, Value)> {
    match argomenti {
        [] => Ok(()),
        [uno, due] if uno == FLAG_FORMATO && due == FORMATO_JSON => Ok(()),
        _ => Err(usage_err(&PublicMessage::Curated(
            "catalog non prende argomenti, salvo --format json",
        ))),
    }
}

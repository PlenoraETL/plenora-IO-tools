//! Unico costruttore della busta, indipendente dall'operazione e dal binding.
use plenora_io_model::{PlenoraIoError, PublicMessage};
use serde_json::{json, Value};

pub fn identita(documento: &mut Value, comando: &str) {
    if let Some(campi) = documento.as_object_mut() {
        campi.insert("component".to_owned(), json!(crate::COMPONENTE));
        campi.insert(
            "component_version".to_owned(),
            json!(env!("CARGO_PKG_VERSION")),
        );
        campi.insert("command".to_owned(), json!(comando));
    }
}

pub fn costruisci(comando: Option<&str>, esito: Result<Value, Value>) -> Value {
    let (status, contratto, chiave, corpo) = match esito {
        Ok(result) => (
            "ok",
            // Motivo fallback: Se il comando non e identificabile usa il contratto della busta generica.
            super::contratto(comando.unwrap_or(crate::COMANDO_IGNOTO)),
            "result",
            result,
        ),
        Err(error) => ("error", "plenora-error-v1".to_owned(), "error", error),
    };
    let mut documento =
        json!({"status": status, "protocol_version": super::PROTOCOLLO, "contract": contratto});
    documento[chiave] = corpo;
    if let Some(comando) = comando {
        identita(&mut documento, comando);
    }
    documento
}

pub fn errore(code: &str, error: &PlenoraIoError) -> Value {
    let mut error_document = campi_errore(code, error);
    if let Some(diagnostics) = &error.row_diagnostics {
        if let Ok(document) = serde_json::to_value(diagnostics.as_ref()) {
            // ROW-DIAGNOSTICS-1.0 colloca il documento sotto details.
            error_document["details"] = json!({"row_diagnostics": document});
        } else {
            let situation = plenora_io_model::error_table::Situation::InvalidRowDiagnostics;
            error_document = campi_errore(
                situation.rule().wire_code,
                &situation.error_with(&PublicMessage::Curated(
                    "diagnostica row-scoped interna non conforme e non emessa",
                )),
            );
        }
    }
    if let Some(quota) = &error.quota_details {
        if error_document.get("details").is_none() {
            error_document["details"] = json!({});
        }
        error_document["details"]["quota"] = json!(quota.quota);
        error_document["details"]["observed"] = json!(quota.observed);
        error_document["details"]["limit"] = json!(quota.limit);
    }
    if let Some(reason) = error.capability_reason {
        if error_document.get("details").is_none() {
            error_document["details"] = json!({});
        }
        error_document["details"]["capability_reason"] = json!(reason);
    }
    let busta_intera = costruisci(None, Err(error_document));
    // ERR-011 misura la busta **intera**, e qui e' dove ogni busta d'errore
    // della libreria nasce. La riserva tiene conto dei campi d'identita' che il
    // binding aggiungera' dopo: senza, una busta al limite passerebbe di qui e
    // sforerebbe nel punto in cui nessuno guarda piu'.
    super::entro_il_tetto_dell_errore(busta_intera, super::RISERVA_IDENTITA).0
}

fn campi_errore(code: &str, error: &PlenoraIoError) -> Value {
    let error_document = json!({
        "category": error.category,
        "phase": error.phase,
        "remote_effect": error.remote_effect,
        "retry": error.retry,
        "code": code,
        "message": error.message,
    });
    error_document
}

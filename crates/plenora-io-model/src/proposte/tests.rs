use super::*;

#[test]
fn le_proposte_vuote_si_serializzano_con_tre_elenchi_vuoti() {
    let json = serde_json::to_value(Proposte::default()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"crs": [], "dbf_encoding": [], "geometry": []})
    );
    assert!(Proposte::default().vuote());
}

#[test]
fn le_ragioni_viaggiano_in_snake_case() {
    let proposta = PropostaCrs {
        id: "EPSG:4326".to_owned(),
        reason: RagioneCrs::GeographicExtent,
    };
    assert_eq!(
        serde_json::to_value(&proposta).unwrap(),
        serde_json::json!({"id": "EPSG:4326", "reason": "geographic_extent"})
    );
    let righe = RigheStimate {
        rows: 7,
        source: FonteRighe::Header,
    };
    assert_eq!(
        serde_json::to_value(righe).unwrap(),
        serde_json::json!({"rows": 7, "source": "header"})
    );
    let geometria = PropostaGeometria {
        options: BTreeMap::from([
            ("x_column".to_owned(), "lon".to_owned()),
            ("y_column".to_owned(), "lat".to_owned()),
        ]),
        reason: RagioneGeometria::NameAndType,
    };
    let json = serde_json::to_value(&geometria).unwrap();
    assert_eq!(json["options"]["x_column"], "lon");
    assert_eq!(json["reason"], "name_and_type");
    let riletta: PropostaGeometria = serde_json::from_value(json).unwrap();
    assert_eq!(riletta, geometria);
}

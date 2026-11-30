//! Le celle pubbliche dei dieci formati devono descrivere il catalogo consegnato.
#[test]
fn tabella_pubblica_dei_formati_corrisponde_al_catalogo() {
    let doc = include_str!("../../../docs/PRODUCT.md");
    let table = doc.split("## I dieci driver").nth(1).unwrap();
    let catalog = plenora_io_tools::cmd_catalog();
    let drivers = catalog["drivers"].as_array().unwrap();
    let rows: Vec<_> = table
        .lines()
        .skip_while(|line| !line.starts_with("| Id |"))
        .skip(2)
        .take_while(|line| line.starts_with('|'))
        .collect();
    assert_eq!(rows.len(), drivers.len());
    for row in rows {
        let cells: Vec<_> = row.trim_matches('|').split('|').map(str::trim).collect();
        assert_eq!(cells.len(), 9);
        let driver = drivers.iter().find(|d| d["id"] == cells[0]).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(cells[1]).unwrap(),
            driver["recognised_suffixes"]
        );
        for (column, key) in [
            (2, "direction"),
            (4, "native_read_mode"),
            (5, "read_mode"),
            (7, "fidelity_class"),
        ] {
            assert_eq!(
                cells[column],
                driver[key].as_str().unwrap(),
                "{}: {key}",
                cells[0]
            );
        }
        assert_eq!(
            cells[3],
            // Motivo fallback: La tabella pubblica rappresenta la feature nulla con la parola assente.
            driver["required_feature"].as_str().unwrap_or("assente")
        );
        assert_eq!(
            cells[6],
            format!(
                "{} / {}",
                driver["spatial_pruning_support"].as_str().unwrap(),
                driver["predicate_pruning_support"].as_str().unwrap()
            )
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(cells[8]).unwrap(),
            driver["write_capabilities"]["allowed_types"]
        );
    }
}

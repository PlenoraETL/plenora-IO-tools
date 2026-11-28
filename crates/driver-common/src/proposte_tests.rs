use super::{proposte_geometria, ClasseColonna};

#[test]
fn nomi_e_tipi_decidono_insieme() {
    let proposte = proposte_geometria(&[
        ("id", ClasseColonna::Numero),
        ("Lon", ClasseColonna::Numero),
        ("LAT", ClasseColonna::Numero),
        ("geom", ClasseColonna::Testo),
        ("x", ClasseColonna::Testo), // testo: non e' una coordinata
        ("y", ClasseColonna::Numero),
    ]);
    assert_eq!(proposte.len(), 2);
    assert_eq!(proposte[0].options["wkt_column"], "geom");
    assert_eq!(proposte[1].options["x_column"], "Lon");
    assert_eq!(proposte[1].options["y_column"], "LAT");
}

#[test]
fn un_nome_ripetuto_o_nessun_nome_noto_non_propone_nulla() {
    assert!(proposte_geometria(&[
        ("geom", ClasseColonna::Testo),
        ("GEOM", ClasseColonna::Testo),
    ])
    .is_empty());
    assert!(
        proposte_geometria(&[("a", ClasseColonna::Testo), ("b", ClasseColonna::Numero),])
            .is_empty()
    );
}

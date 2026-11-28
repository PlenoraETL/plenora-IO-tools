use super::{TextEncoding, CODIFICHE_SCELTA};

#[test]
fn ogni_nome_ammesso_fa_il_giro() {
    for nome in CODIFICHE_SCELTA {
        let codifica = TextEncoding::da_nome(nome).expect("nome ammesso");
        assert_eq!(codifica.nome(), Some(*nome), "{nome}");
    }
    assert_eq!(TextEncoding::da_nome("latin1"), None);
    assert_eq!(TextEncoding::AmbiguousAnsi.nome(), None);
}

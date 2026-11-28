use super::Curve;

#[test]
fn curve_default_e_serde() {
    assert_eq!(Curve::default(), Curve::Conserva);
    for curve in [
        Curve::Conserva,
        Curve::Rifiuta,
        Curve::Linearizza { passo_gradi: 2.0 },
    ] {
        let json = serde_json::to_string(&curve).unwrap();
        assert_eq!(serde_json::from_str::<Curve>(&json).unwrap(), curve);
    }
}

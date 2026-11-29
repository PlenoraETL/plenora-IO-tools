use crate::wkb_visit::{visit, VisitError};
use plenora_io_core::registry::descrittori::{geoparquet, gpkg};
use plenora_io_model::limits::WkbLimits;

fn point() -> Vec<u8> {
    let mut bytes = vec![1, 1, 0, 0, 0];
    bytes.extend_from_slice(&1.0_f64.to_le_bytes());
    bytes.extend_from_slice(&2.0_f64.to_le_bytes());
    bytes
}

fn limits() -> WkbLimits {
    WkbLimits {
        max_cell_bytes: usize::MAX,
        max_components: usize::MAX,
        max_depth: usize::MAX,
    }
}

#[test]
fn entrambi_i_formati_rifiutano_code_e_tipi_indeterminati() {
    for descriptor in [&gpkg::DESCRIPTOR, &geoparquet::DESCRIPTOR] {
        let policy = descriptor.wkb_visit_policy();
        let clean = point();
        assert!(visit(&clean, &limits(), policy).is_ok());
        let mut tail = clean.clone();
        tail.push(0);
        assert!(visit(&tail, &limits(), policy).is_err());
        for kind in [13_u32, 0x8000_0101] {
            let mut unknown = clean.clone();
            unknown[1..5].copy_from_slice(&kind.to_le_bytes());
            if kind & 0x8000_0000 != 0 {
                unknown.extend_from_slice(&3.0_f64.to_le_bytes());
            }
            assert!(visit(&unknown, &limits(), policy).is_err());
        }
    }
}

#[test]
fn profondita_contrattuale_32_anche_se_il_chiamante_ammette_di_piu() {
    let mut bytes = point();
    for _ in 0..32 {
        let mut parent = vec![1, 7, 0, 0, 0, 1, 0, 0, 0];
        parent.extend_from_slice(&bytes);
        bytes = parent;
    }
    for descriptor in [&gpkg::DESCRIPTOR, &geoparquet::DESCRIPTOR] {
        assert!(visit(&bytes, &limits(), descriptor.wkb_visit_policy()).is_ok());
        let mut parent = vec![1, 7, 0, 0, 0, 1, 0, 0, 0];
        parent.extend_from_slice(&bytes);
        assert!(matches!(
            visit(&parent, &limits(), descriptor.wkb_visit_policy()),
            Err(VisitError::Depth)
        ));
    }
}

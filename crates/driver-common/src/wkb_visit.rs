//! Visita strutturale WKB: forma, bbox e conteggi senza costruire geometrie.
use plenora_io_core::descriptor::WkbVisitPolicy;
use plenora_io_model::{
    contract::CoordinateDimensions, limits::WkbLimits, quota::Quota, wkb::membro_ammesso,
    ErrorPhase, PlenoraIoError, PublicMessage,
};

pub enum VisitError {
    Message(&'static str),
    Depth,
    Quota(Quota),
}
impl VisitError {
    pub fn into_error(
        self,
        error: fn(&PublicMessage) -> PlenoraIoError,
        phase: ErrorPhase,
    ) -> PlenoraIoError {
        match self {
            Self::Message(text) => error(&PublicMessage::Curated(text)),
            Self::Depth => error(&PublicMessage::Curated(
                "WKB annidato troppo in profondita'",
            )),
            Self::Quota(quota) => quota.exceeded(phase),
        }
    }
}
type Result<T> = std::result::Result<T, VisitError>;
pub struct Measurement {
    pub empty: bool,
    pub bbox: Option<[f64; 4]>,
    pub bytes: usize,
    pub components: usize,
    pub coordinates: usize,
    pub dimensions: CoordinateDimensions,
}
struct Visitor {
    policy: WkbVisitPolicy,
    remaining: usize,
    max_depth: usize,
    bbox: [f64; 4],
    coordinates: usize,
}
fn u32_at(bytes: &[u8], offset: usize, little: bool) -> Result<u32> {
    let raw = bytes
        .get(offset..offset.saturating_add(4))
        .ok_or(VisitError::Message("WKB troncato: manca il conteggio"))?;
    let raw = [raw[0], raw[1], raw[2], raw[3]];
    Ok(if little {
        u32::from_le_bytes(raw)
    } else {
        u32::from_be_bytes(raw)
    })
}
const fn f64_at(bytes: &[u8], little: bool) -> f64 {
    let raw = [
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ];
    if little {
        f64::from_le_bytes(raw)
    } else {
        f64::from_be_bytes(raw)
    }
}
fn count(bytes: &[u8], offset: usize, width: usize, little: bool) -> Result<usize> {
    let count = usize::try_from(u32_at(bytes, offset, little)?)
        .map_err(|_| VisitError::Message("overflow delle dimensioni WKB"))?;
    if count
        .checked_mul(width)
        .is_none_or(|length| length > bytes.len().saturating_sub(offset.saturating_add(4)))
    {
        return Err(VisitError::Message(
            "conteggio WKB oltre i byte disponibili",
        ));
    }
    Ok(count)
}
impl Visitor {
    fn charge(&mut self, count: usize) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(count)
            .ok_or(VisitError::Quota(Quota::WkbComponents))?;
        Ok(())
    }
    fn coordinate(&mut self, bytes: &[u8], little: bool) {
        self.coordinates += 1;
        if self.policy.bbox {
            let x = f64_at(bytes, little);
            let y = f64_at(&bytes[8..], little);
            // Comparisons deliberately retain the previous NaN behaviour.
            if x < self.bbox[0] {
                self.bbox[0] = x;
            }
            if y < self.bbox[1] {
                self.bbox[1] = y;
            }
            if x > self.bbox[2] {
                self.bbox[2] = x;
            }
            if y > self.bbox[3] {
                self.bbox[3] = y;
            }
        }
    }
    fn sequence(
        &mut self,
        bytes: &[u8],
        offset: &mut usize,
        width: usize,
        little: bool,
    ) -> Result<usize> {
        let points = count(bytes, *offset, width, little)?;
        self.charge(points)?;
        *offset += 4;
        let end = *offset + points * width; // count proved this range fits the payload.
        if self.policy.bbox {
            for coordinate in bytes[*offset..end].chunks_exact(width) {
                self.coordinate(coordinate, little);
            }
        } else {
            self.coordinates += points;
        }
        *offset = end;
        Ok(points)
    }
    fn geometry(
        &mut self,
        bytes: &[u8],
        depth: usize,
    ) -> Result<(bool, usize, u32, CoordinateDimensions)> {
        if depth > self.max_depth {
            return Err(VisitError::Depth);
        }
        if bytes.len() < 5 {
            return Err(VisitError::Message("WKB troppo corto per l'header base"));
        }
        let little = match bytes[0] {
            0 => false,
            1 => true,
            _ => return Err(VisitError::Message("byte order WKB non valido")),
        };
        let raw = u32_at(bytes, 1, little)?;
        let mut offset = 5;
        let (kind, dimensions) = if raw & 0xE000_0000 != 0 {
            if raw & 0x2000_0000 != 0 {
                if bytes.len() < 9 {
                    return Err(VisitError::Message("WKB EWKB troncato: manca il SRID"));
                }
                offset = 9;
            }
            (
                raw & 0x1FFF_FFFF,
                2 + usize::from(raw & 0x8000_0000 != 0) + usize::from(raw & 0x4000_0000 != 0),
            )
        } else {
            let dimensions = match raw / 1000 {
                0 => 2,
                1 | 2 => 3,
                3 => 4,
                _ => return Err(VisitError::Message("flavor WKB ISO non riconosciuto")),
            };
            (raw % 1000, dimensions)
        };
        let width = dimensions * 8;
        let dimension_kind = if raw & 0xE000_0000 != 0 {
            match (raw & 0x8000_0000 != 0, raw & 0x4000_0000 != 0) {
                (false, false) => CoordinateDimensions::Xy,
                (true, false) => CoordinateDimensions::Xyz,
                (false, true) => CoordinateDimensions::Xym,
                (true, true) => CoordinateDimensions::Xyzm,
            }
        } else {
            match raw / 1000 {
                1 => CoordinateDimensions::Xyz,
                2 => CoordinateDimensions::Xym,
                3 => CoordinateDimensions::Xyzm,
                _ => CoordinateDimensions::Xy,
            }
        };
        if !self.policy.extended && kind > 7 {
            return Err(VisitError::Message("tipo WKB non determinabile"));
        }
        let empty = match kind {
            1 => {
                self.charge(1)?;
                let point = bytes
                    .get(offset..offset + width)
                    .ok_or(VisitError::Message(
                        "WKB Point troncato: mancano le coordinate",
                    ))?;
                self.coordinate(point, little);
                offset += width;
                point
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .all(|value| f64_at(value, little).is_nan())
            }
            2 | 8 => self.sequence(bytes, &mut offset, width, little)? == 0,
            3 | 17 => {
                let rings = count(bytes, offset, 4, little)?;
                offset += 4;
                let mut empty = true;
                for _ in 0..rings {
                    empty &= self.sequence(bytes, &mut offset, width, little)? == 0;
                }
                empty
            }
            4..=7 | 9..=12 | 15..=16 => {
                let children = count(bytes, offset, 9, little)?;
                self.charge(children)?;
                offset += 4;
                let mut empty = true;
                for _ in 0..children {
                    let (child_empty, size, child_kind, _) =
                        self.geometry(&bytes[offset..], depth + 1)?;
                    if self.policy.check_members && !membro_ammesso(kind, child_kind) {
                        return Err(VisitError::Message(
                            "aggregato WKB con membro di tipo non ammesso",
                        ));
                    }
                    empty &= child_empty;
                    offset += size;
                }
                empty
            }
            _ => return Err(VisitError::Message("tipo WKB non determinabile")),
        };
        Ok((empty, offset, kind, dimension_kind))
    }
}
/// # Errors
/// Rifiuta tipi indeterminati, code, troncamenti e quote esaurite.
pub fn visit(bytes: &[u8], limits: &WkbLimits, policy: WkbVisitPolicy) -> Result<Measurement> {
    if bytes.len() > limits.max_cell_bytes {
        return Err(VisitError::Quota(Quota::WkbCellBytes));
    }
    let mut visitor = Visitor {
        policy,
        remaining: limits.max_components,
        max_depth: limits
            .max_depth
            .min(policy.max_depth)
            .min(plenora_io_model::limits::PROFONDITA_WKB_CONTRATTO),
        bbox: [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        coordinates: 0,
    };
    let (empty, consumed, _, dimensions) = visitor.geometry(bytes, 0)?;
    if consumed != bytes.len() {
        return Err(VisitError::Message("byte residui dopo la geometria WKB"));
    }
    Ok(Measurement {
        empty,
        bbox: visitor
            .bbox
            .iter()
            .all(|v| v.is_finite())
            .then_some(visitor.bbox),
        bytes: consumed,
        components: limits.max_components - visitor.remaining,
        coordinates: visitor.coordinates,
        dimensions,
    })
}

/// Misure dell'AST gia' decodificato: il codec nativo non ripete la visita dei figli.
#[derive(Default)]
pub struct AstMeasurement {
    pub iso_bytes: usize,
    pub coordinates: usize,
}
#[must_use]
pub fn geometry_measurement(geometry: &plenora_io_model::wkb::WkbGeometry) -> AstMeasurement {
    let mut result = value_measurement(&geometry.value, geometry.dimensions);
    result.iso_bytes = result.iso_bytes.saturating_add(5);
    result
}
#[must_use]
pub fn value_measurement(
    value: &plenora_io_model::wkb::WkbValue,
    dimensions: plenora_io_model::contract::CoordinateDimensions,
) -> AstMeasurement {
    use plenora_io_model::{contract::CoordinateDimensions, wkb::WkbValue};
    let width = match dimensions {
        CoordinateDimensions::Xy | CoordinateDimensions::Unknown => 16,
        CoordinateDimensions::Xyz | CoordinateDimensions::Xym => 24,
        CoordinateDimensions::Xyzm => 32,
    };
    match value {
        WkbValue::Point(_) => AstMeasurement {
            iso_bytes: width,
            coordinates: 1,
        },
        WkbValue::LineString(points) | WkbValue::CircularString(points) => AstMeasurement {
            iso_bytes: 4_usize.saturating_add(points.len().saturating_mul(width)),
            coordinates: points.len(),
        },
        WkbValue::Polygon(rings) | WkbValue::Triangle(rings) => rings.iter().fold(
            AstMeasurement {
                iso_bytes: 4,
                coordinates: 0,
            },
            |mut total, ring| {
                total.coordinates += ring.len();
                total.iso_bytes = total
                    .iso_bytes
                    .saturating_add(4_usize.saturating_add(ring.len().saturating_mul(width)));
                total
            },
        ),
        WkbValue::MultiPoint(children)
        | WkbValue::MultiLineString(children)
        | WkbValue::MultiPolygon(children)
        | WkbValue::GeometryCollection(children)
        | WkbValue::CompoundCurve(children)
        | WkbValue::CurvePolygon(children)
        | WkbValue::MultiCurve(children)
        | WkbValue::MultiSurface(children)
        | WkbValue::PolyhedralSurface(children)
        | WkbValue::Tin(children) => children.iter().fold(
            AstMeasurement {
                iso_bytes: 4,
                coordinates: 0,
            },
            |mut total, child| {
                let child = geometry_measurement(child);
                total.coordinates += child.coordinates;
                total.iso_bytes = total.iso_bytes.saturating_add(child.iso_bytes);
                total
            },
        ),
    }
}

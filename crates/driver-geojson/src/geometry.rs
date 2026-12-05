use std::io::Write;

use plenora_io_model::contract::CoordinateDimensions;
use plenora_io_model::wkb::{WkbCoordinate, WkbGeometry, WkbValue};
use plenora_io_model::{NumeroStrutturale, PlenoraIoError, PublicMessage, Result};

pub fn format_error(reason: &PublicMessage) -> PlenoraIoError {
    PlenoraIoError::formato_redatto("geojson", reason)
}

pub fn position(
    ordinates: &[f64],
) -> std::result::Result<(WkbCoordinate, CoordinateDimensions), PublicMessage> {
    let dimensions = match ordinates.len() {
        2 => CoordinateDimensions::Xy,
        3 => CoordinateDimensions::Xyz,
        n => {
            // Il numero di ordinate e' un conteggio, non un valore letto:
            // dice quante ce n'erano, non che cosa contenevano.
            return Err(PublicMessage::CuratedWith(
                "posizione GeoJSON con ordinate diverse dalle 2 o 3 attese:",
                NumeroStrutturale::Conteggio(driver_common::saturating_u64(n)),
            ));
        }
    };
    if ordinates.iter().any(|ordinate| !ordinate.is_finite()) {
        return Err(PublicMessage::Curated(
            "posizione GeoJSON con ordinata non finita",
        ));
    }
    Ok((
        WkbCoordinate {
            x: ordinates[0],
            y: ordinates[1],
            z: ordinates.get(2).copied(),
            m: None,
        },
        dimensions,
    ))
}

pub fn require_uniform_dimensions(
    known: &mut Option<CoordinateDimensions>,
    current: CoordinateDimensions,
) -> std::result::Result<(), PublicMessage> {
    match known {
        Some(value) if *value != current => Err(PublicMessage::Curated(
            "dimensionalità GeoJSON non uniforme",
        )),
        Some(_) => Ok(()),
        None => {
            *known = Some(current);
            Ok(())
        }
    }
}

pub fn geometry_dimensions(
    geometries: &[WkbGeometry],
    empty_error: &'static str,
) -> std::result::Result<CoordinateDimensions, PublicMessage> {
    let dimensions = geometries
        .first()
        .map(|geometry| geometry.dimensions)
        .ok_or(PublicMessage::Curated(empty_error))?;
    if geometries
        .iter()
        .any(|geometry| geometry.dimensions != dimensions)
    {
        return Err(PublicMessage::Curated(
            "dimensionalità GeoJSON non uniforme",
        ));
    }
    Ok(dimensions)
}

/// Scrive direttamente il modello WKB lossless come `GeoJSON`, preservando Z.
pub fn write_wkb_geojson<W: Write>(writer: &mut W, geometry: &WkbGeometry) -> Result<()> {
    validate_wkb_geojson_geometry(geometry)?;
    write_wkb_geojson_unchecked(writer, geometry)
}

fn validate_wkb_geojson_geometry(geometry: &WkbGeometry) -> Result<()> {
    if !matches!(
        geometry.dimensions,
        CoordinateDimensions::Xy | CoordinateDimensions::Xyz
    ) {
        return Err(format_error(&PublicMessage::Curated(
            "GeoJSON supporta solo coordinate XY o XYZ",
        )));
    }
    match &geometry.value {
        WkbValue::Point(coordinate) => validate_wkb_coordinate(coordinate),
        WkbValue::LineString(coordinates) => {
            validate_nonempty(coordinates, "LineString WKB vuota")?;
            coordinates.iter().try_for_each(validate_wkb_coordinate)
        }
        WkbValue::Polygon(rings) => {
            validate_nonempty(rings, "Polygon WKB senza anelli")?;
            for ring in rings {
                validate_nonempty(ring, "Polygon WKB con anello vuoto")?;
                ring.iter().try_for_each(validate_wkb_coordinate)?;
            }
            Ok(())
        }
        WkbValue::MultiPoint(points) => {
            validate_nonempty(points, "geometria WKB multipart/collection vuota")?;
            for point in points {
                if !matches!(point.value, WkbValue::Point(_)) {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiPoint WKB con membro non-Point",
                    )));
                }
                validate_wkb_child(geometry, point)?;
            }
            Ok(())
        }
        WkbValue::MultiLineString(lines) => {
            validate_nonempty(lines, "geometria WKB multipart/collection vuota")?;
            for line in lines {
                if !matches!(line.value, WkbValue::LineString(_)) {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiLineString WKB con membro non-LineString",
                    )));
                }
                validate_wkb_child(geometry, line)?;
            }
            Ok(())
        }
        WkbValue::MultiPolygon(polygons) => {
            validate_nonempty(polygons, "geometria WKB multipart/collection vuota")?;
            for polygon in polygons {
                if !matches!(polygon.value, WkbValue::Polygon(_)) {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiPolygon WKB con membro non-Polygon",
                    )));
                }
                validate_wkb_child(geometry, polygon)?;
            }
            Ok(())
        }
        WkbValue::GeometryCollection(geometries) => {
            validate_nonempty(geometries, "geometria WKB multipart/collection vuota")?;
            for child in geometries {
                validate_wkb_child(geometry, child)?;
            }
            Ok(())
        }
        WkbValue::CircularString(_)
        | WkbValue::CompoundCurve(_)
        | WkbValue::CurvePolygon(_)
        | WkbValue::MultiCurve(_)
        | WkbValue::MultiSurface(_)
        | WkbValue::PolyhedralSurface(_)
        | WkbValue::Tin(_)
        | WkbValue::Triangle(_) => Err(format_error(&PublicMessage::Curated(
            "tipo WKB esteso non rappresentabile in GeoJSON senza linearizzazione",
        ))),
    }
}

fn validate_wkb_child(parent: &WkbGeometry, child: &WkbGeometry) -> Result<()> {
    if child.dimensions != parent.dimensions || child.srid.is_some() {
        return Err(format_error(&PublicMessage::Curated(
            "geometria WKB annidata con dimensioni o SRID incoerenti",
        )));
    }
    validate_wkb_geojson_geometry(child)
}

fn validate_wkb_coordinate(coordinate: &WkbCoordinate) -> Result<()> {
    if !coordinate.x.is_finite()
        || !coordinate.y.is_finite()
        || coordinate.z.is_some_and(|z| !z.is_finite())
    {
        return Err(format_error(&PublicMessage::Curated(
            "coordinata non finita non rappresentabile in GeoJSON",
        )));
    }
    Ok(())
}

pub(crate) fn validate_nonempty<T>(values: &[T], message: &'static str) -> Result<()> {
    if values.is_empty() {
        return Err(format_error(&PublicMessage::Curated(message)));
    }
    Ok(())
}

fn write_wkb_geojson_unchecked<W: Write>(writer: &mut W, geometry: &WkbGeometry) -> Result<()> {
    let dimensions = geometry.dimensions;
    match &geometry.value {
        WkbValue::Point(coordinate) => {
            writer.write_all(b"{\"type\":\"Point\",\"coordinates\":")?;
            write_wkb_position(writer, coordinate, dimensions)?;
            writer.write_all(b"}")?;
        }
        WkbValue::LineString(coordinates) => {
            writer.write_all(b"{\"type\":\"LineString\",\"coordinates\":")?;
            write_wkb_positions(writer, coordinates, dimensions)?;
            writer.write_all(b"}")?;
        }
        WkbValue::Polygon(rings) => {
            writer.write_all(b"{\"type\":\"Polygon\",\"coordinates\":")?;
            write_wkb_polygon(writer, rings, dimensions)?;
            writer.write_all(b"}")?;
        }
        WkbValue::MultiPoint(points) => {
            writer.write_all(b"{\"type\":\"MultiPoint\",\"coordinates\":[")?;
            for (index, point) in points.iter().enumerate() {
                write_separator(writer, index)?;
                let WkbValue::Point(coordinate) = &point.value else {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiPoint WKB con membro non-Point",
                    )));
                };
                write_wkb_position(writer, coordinate, dimensions)?;
            }
            writer.write_all(b"]}")?;
        }
        WkbValue::MultiLineString(lines) => {
            writer.write_all(b"{\"type\":\"MultiLineString\",\"coordinates\":[")?;
            for (index, line) in lines.iter().enumerate() {
                write_separator(writer, index)?;
                let WkbValue::LineString(coordinates) = &line.value else {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiLineString WKB con membro non-LineString",
                    )));
                };
                write_wkb_positions(writer, coordinates, dimensions)?;
            }
            writer.write_all(b"]}")?;
        }
        WkbValue::MultiPolygon(polygons) => {
            writer.write_all(b"{\"type\":\"MultiPolygon\",\"coordinates\":[")?;
            for (index, polygon) in polygons.iter().enumerate() {
                write_separator(writer, index)?;
                let WkbValue::Polygon(rings) = &polygon.value else {
                    return Err(format_error(&PublicMessage::Curated(
                        "MultiPolygon WKB con membro non-Polygon",
                    )));
                };
                write_wkb_polygon(writer, rings, dimensions)?;
            }
            writer.write_all(b"]}")?;
        }
        WkbValue::GeometryCollection(geometries) => {
            writer.write_all(b"{\"type\":\"GeometryCollection\",\"geometries\":[")?;
            for (index, value) in geometries.iter().enumerate() {
                write_separator(writer, index)?;
                write_wkb_geojson_unchecked(writer, value)?;
            }
            writer.write_all(b"]}")?;
        }
        WkbValue::CircularString(_)
        | WkbValue::CompoundCurve(_)
        | WkbValue::CurvePolygon(_)
        | WkbValue::MultiCurve(_)
        | WkbValue::MultiSurface(_)
        | WkbValue::PolyhedralSurface(_)
        | WkbValue::Tin(_)
        | WkbValue::Triangle(_) => {
            return Err(format_error(&PublicMessage::Curated(
                "tipo WKB esteso non rappresentabile in GeoJSON senza linearizzazione",
            )))
        }
    }
    Ok(())
}

fn write_wkb_position<W: Write>(
    writer: &mut W,
    coordinate: &WkbCoordinate,
    dimensions: CoordinateDimensions,
) -> Result<()> {
    writer.write_all(b"[")?;
    serde_json::to_writer(&mut *writer, &coordinate.x).map_err(|_| {
        format_error(&PublicMessage::Curated(
            "serializzazione JSON della coordinata fallita",
        ))
    })?;
    writer.write_all(b",")?;
    serde_json::to_writer(&mut *writer, &coordinate.y).map_err(|_| {
        format_error(&PublicMessage::Curated(
            "serializzazione JSON della coordinata fallita",
        ))
    })?;
    if dimensions == CoordinateDimensions::Xyz {
        writer.write_all(b",")?;
        serde_json::to_writer(
            &mut *writer,
            &coordinate.z.ok_or_else(|| {
                format_error(&PublicMessage::Curated("coordinata XYZ senza ordinata z"))
            })?,
        )
        .map_err(|_| {
            format_error(&PublicMessage::Curated(
                "serializzazione JSON della coordinata fallita",
            ))
        })?;
    }
    writer.write_all(b"]")?;
    Ok(())
}

fn write_wkb_positions<W: Write>(
    writer: &mut W,
    coordinates: &[WkbCoordinate],
    dimensions: CoordinateDimensions,
) -> Result<()> {
    writer.write_all(b"[")?;
    for (index, coordinate) in coordinates.iter().enumerate() {
        write_separator(writer, index)?;
        write_wkb_position(writer, coordinate, dimensions)?;
    }
    writer.write_all(b"]")?;
    Ok(())
}

fn write_wkb_polygon<W: Write>(
    writer: &mut W,
    rings: &[Vec<WkbCoordinate>],
    dimensions: CoordinateDimensions,
) -> Result<()> {
    writer.write_all(b"[")?;
    for (index, ring) in rings.iter().enumerate() {
        write_separator(writer, index)?;
        write_wkb_positions(writer, ring, dimensions)?;
    }
    writer.write_all(b"]")?;
    Ok(())
}

pub(crate) fn write_separator<W: Write>(writer: &mut W, index: usize) -> Result<()> {
    if index > 0 {
        writer.write_all(b",")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;

//! Il convertitore `geojson::GeometryValue -> WKB` e lo scrittore `geo_types ->
//! GeoJSON`: li usano le prove e il fuzzer (round-trip geo -> JSON -> WKB -> geo),
//! non il prodotto, che legge GeoJSON con il parser progressivo e scrive dal
//! modello WKB. Compilato solo con `cfg(test)` o con la feature `sonde`
//! (plenora-fuzz): fuori dal conto del prodotto per costruzione.

use std::io::Write;

use plenora_io_model::contract::CoordinateDimensions;
use plenora_io_model::wkb::{
    encode_wkb_into_bounded, WkbCoordinate, WkbFlavor, WkbGeometry, WkbValue,
};
use plenora_io_model::{PublicMessage, Result};

use crate::geometry::{
    format_error, geometry_dimensions, position, require_uniform_dimensions, validate_nonempty,
    write_separator,
};

fn positions(
    values: &[geojson::Position],
) -> std::result::Result<(Vec<WkbCoordinate>, CoordinateDimensions), PublicMessage> {
    let mut coordinates = Vec::with_capacity(values.len());
    let mut dimensions = None;
    for value in values {
        // `geojson::Position` dalla 1.0.0 e' una struct su `tinyvec`, non un
        // `Vec<f64>`: niente `Deref`, ma `as_slice` da' la stessa fetta, e
        // `position` continua a non sapere da dove arrivi.
        let (coordinate, current) = position(value.as_slice())?;
        require_uniform_dimensions(&mut dimensions, current)?;
        coordinates.push(coordinate);
    }
    let dimensions =
        dimensions.ok_or(PublicMessage::Curated("geometria GeoJSON senza coordinate"))?;
    Ok((coordinates, dimensions))
}

fn polygon_coordinates(
    values: &[Vec<geojson::Position>],
) -> std::result::Result<(Vec<Vec<WkbCoordinate>>, CoordinateDimensions), PublicMessage> {
    let mut rings = Vec::with_capacity(values.len());
    let mut dimensions = None;
    for value in values {
        let (ring, current) = positions(value)?;
        require_uniform_dimensions(&mut dimensions, current)?;
        rings.push(ring);
    }
    let dimensions = dimensions.ok_or(PublicMessage::Curated("Polygon GeoJSON senza anelli"))?;
    Ok((rings, dimensions))
}

fn line_geometry(values: &[geojson::Position]) -> std::result::Result<WkbGeometry, PublicMessage> {
    let (coordinates, dimensions) = positions(values)?;
    Ok(WkbGeometry {
        value: WkbValue::LineString(coordinates),
        dimensions,
        srid: None,
    })
}

fn polygon_geometry(
    values: &[Vec<geojson::Position>],
) -> std::result::Result<WkbGeometry, PublicMessage> {
    let (rings, dimensions) = polygon_coordinates(values)?;
    Ok(WkbGeometry {
        value: WkbValue::Polygon(rings),
        dimensions,
        srid: None,
    })
}

/// La conversione come era prima del lotto S12, per la sola sonda che
/// confronta i due confini.
///
/// Sostituire un deserializzatore rompe l'insieme accettato senza rompere un
/// test: l'insieme e' molto piu' grande del corpus che lo descrive. Finche' la
/// crate `geojson` resta una dipendenza -- la scrittura la usa -- tenerla come
/// oracolo costa nulla e prova qualcosa che nessun'altra sonda prova.
#[cfg(test)]
pub fn converti_per_confronto(value: &geojson::GeometryValue) -> Result<WkbGeometry> {
    convert(value).map_err(|messaggio| format_error(&messaggio))
}

fn convert(value: &geojson::GeometryValue) -> std::result::Result<WkbGeometry, PublicMessage> {
    // Dalla 1.0.0 le varianti sono **struct**: `Point { coordinates }` invece
    // di `Point(..)`. Il nome del campo entra nei pattern, e la conversione
    // resta la stessa.
    use geojson::GeometryValue::{
        GeometryCollection, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon,
    };

    let (value, dimensions) = match value {
        Point { coordinates } => {
            let (coordinate, dimensions) = position(coordinates.as_slice())?;
            (WkbValue::Point(coordinate), dimensions)
        }
        LineString { coordinates } => return line_geometry(coordinates),
        Polygon { coordinates } => return polygon_geometry(coordinates),
        MultiPoint {
            coordinates: values,
        } => {
            let (coordinates, dimensions) = positions(values)?;
            let geometries = coordinates
                .into_iter()
                .map(|coordinate| WkbGeometry {
                    value: WkbValue::Point(coordinate),
                    dimensions,
                    srid: None,
                })
                .collect();
            (WkbValue::MultiPoint(geometries), dimensions)
        }
        MultiLineString {
            coordinates: values,
        } => {
            let geometries = values
                .iter()
                .map(|value| line_geometry(value))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let dimensions = geometry_dimensions(&geometries, "MultiLineString GeoJSON vuota")?;
            (WkbValue::MultiLineString(geometries), dimensions)
        }
        MultiPolygon {
            coordinates: values,
        } => {
            let geometries = values
                .iter()
                .map(|value| polygon_geometry(value))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let dimensions = geometry_dimensions(&geometries, "MultiPolygon GeoJSON vuota")?;
            (WkbValue::MultiPolygon(geometries), dimensions)
        }
        GeometryCollection { geometries: values } => {
            let geometries = values
                .iter()
                .map(|geometry| convert(&geometry.value))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let dimensions = geometry_dimensions(&geometries, "GeometryCollection GeoJSON vuota")?;
            (WkbValue::GeometryCollection(geometries), dimensions)
        }
    };
    Ok(WkbGeometry {
        value,
        dimensions,
        srid: None,
    })
}

/// Emette WKB ISO XY/XYZ little-endian da una `geojson::GeometryValue`
/// (lettura), senza
/// passare da geo_types. Le posizioni devono avere dimensionalità uniforme:
/// una quarta ordinata è rifiutata perché GeoJSON non le assegna una semantica
/// M interoperabile.
#[doc(hidden)] // esposto anche per il fuzzer (plenora-fuzz)
/// Converte una geometria `GeoJSON` in WKB, **senza superare** `max_bytes`.
///
/// Il tetto e' quello configurato: il testo JSON grezzo e' gia' stato
/// controllato dal chiamante, ma la codifica WKB puo' essere piu' grande di
/// quel testo — una `LineString` con poche cifre per coordinata occupa meno
/// caratteri di quanti byte servano ai suoi `f64`.
///
/// Su errore `out` e' lasciato **vuoto**, come in
/// [`encode_wkb_into_bounded`]: la postcondizione e' uniforme, il buffer
/// contiene una codifica completa oppure niente. Vale anche quando a fallire
/// e' la conversione, prima che venga scritto un solo byte.
pub fn wkb_from_gj_value(
    value: &geojson::GeometryValue,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<()> {
    // Il canale era `Result<(), String>`, e l'ultimo passo convertiva un
    // `PlenoraIoError` in testo per rispettarlo: un errore gia' strutturato
    // veniva appiattito in una stringa proprio dove usciva dal modulo. Ora
    // esce com'e'.
    let geometry = convert(value)
        .map_err(|messaggio| format_error(&messaggio))
        .inspect_err(|_| out.clear())?;
    encode_wkb_into_bounded(&geometry, WkbFlavor::Iso, out, max_bytes)
}

/// Scrive una geometria geo_types come oggetto GeoJSON direttamente nel writer.
#[doc(hidden)] // esposto anche per il fuzzer (plenora-fuzz)
pub fn write_geo_geojson<W: Write>(
    writer: &mut W,
    geometry: &geo_types::Geometry<f64>,
) -> Result<()> {
    validate_geo_geometry(geometry)?;
    write_geo_geojson_unchecked(writer, geometry)
}

fn validate_geo_geometry(geometry: &geo_types::Geometry<f64>) -> Result<()> {
    use geo_types::Geometry;

    match geometry {
        Geometry::Point(point) => validate_xy(point.x(), point.y()),
        Geometry::LineString(line) => validate_geo_line(line),
        Geometry::Polygon(polygon) => validate_geo_polygon(polygon),
        Geometry::MultiPoint(points) => {
            validate_nonempty(&points.0, "MultiPoint GeoJSON vuota")?;
            points
                .0
                .iter()
                .try_for_each(|point| validate_xy(point.x(), point.y()))
        }
        Geometry::MultiLineString(lines) => {
            validate_nonempty(&lines.0, "MultiLineString GeoJSON vuota")?;
            lines.0.iter().try_for_each(validate_geo_line)
        }
        Geometry::MultiPolygon(polygons) => {
            validate_nonempty(&polygons.0, "MultiPolygon GeoJSON vuota")?;
            polygons.0.iter().try_for_each(validate_geo_polygon)
        }
        Geometry::GeometryCollection(collection) => {
            validate_nonempty(&collection.0, "GeometryCollection GeoJSON vuota")?;
            collection.0.iter().try_for_each(validate_geo_geometry)
        }
        _ => Err(format_error(&PublicMessage::Curated(
            "geometria con Z/M non rappresentabile in GeoJSON 2D",
        ))),
    }
}

fn validate_xy(x: f64, y: f64) -> Result<()> {
    if !x.is_finite() || !y.is_finite() {
        return Err(format_error(&PublicMessage::Curated(
            "coordinata non finita non rappresentabile in GeoJSON",
        )));
    }
    Ok(())
}

fn validate_geo_line(line: &geo_types::LineString<f64>) -> Result<()> {
    validate_nonempty(&line.0, "LineString GeoJSON vuota")?;
    line.0
        .iter()
        .try_for_each(|coordinate| validate_xy(coordinate.x, coordinate.y))
}

fn validate_geo_polygon(polygon: &geo_types::Polygon<f64>) -> Result<()> {
    validate_geo_line(polygon.exterior())?;
    polygon.interiors().iter().try_for_each(validate_geo_line)
}

fn write_geo_geojson_unchecked<W: Write>(
    writer: &mut W,
    geometry: &geo_types::Geometry<f64>,
) -> Result<()> {
    use geo_types::Geometry;

    match geometry {
        Geometry::Point(point) => {
            writer.write_all(b"{\"type\":\"Point\",\"coordinates\":")?;
            write_position(writer, point.x(), point.y())?;
            writer.write_all(b"}")?;
        }
        Geometry::LineString(line) => {
            writer.write_all(b"{\"type\":\"LineString\",\"coordinates\":")?;
            write_line(writer, line)?;
            writer.write_all(b"}")?;
        }
        Geometry::Polygon(polygon) => {
            writer.write_all(b"{\"type\":\"Polygon\",\"coordinates\":")?;
            write_polygon(writer, polygon)?;
            writer.write_all(b"}")?;
        }
        Geometry::MultiPoint(points) => {
            writer.write_all(b"{\"type\":\"MultiPoint\",\"coordinates\":[")?;
            for (index, point) in points.0.iter().enumerate() {
                write_separator(writer, index)?;
                write_position(writer, point.x(), point.y())?;
            }
            writer.write_all(b"]}")?;
        }
        Geometry::MultiLineString(lines) => {
            writer.write_all(b"{\"type\":\"MultiLineString\",\"coordinates\":[")?;
            for (index, line) in lines.0.iter().enumerate() {
                write_separator(writer, index)?;
                write_line(writer, line)?;
            }
            writer.write_all(b"]}")?;
        }
        Geometry::MultiPolygon(polygons) => {
            writer.write_all(b"{\"type\":\"MultiPolygon\",\"coordinates\":[")?;
            for (index, polygon) in polygons.0.iter().enumerate() {
                write_separator(writer, index)?;
                write_polygon(writer, polygon)?;
            }
            writer.write_all(b"]}")?;
        }
        Geometry::GeometryCollection(collection) => {
            writer.write_all(b"{\"type\":\"GeometryCollection\",\"geometries\":[")?;
            for (index, geometry) in collection.0.iter().enumerate() {
                write_separator(writer, index)?;
                write_geo_geojson_unchecked(writer, geometry)?;
            }
            writer.write_all(b"]}")?;
        }
        _ => {
            return Err(format_error(&PublicMessage::Curated(
                "geometria con Z/M non rappresentabile in GeoJSON 2D",
            )))
        }
    }
    Ok(())
}

fn write_position<W: Write>(writer: &mut W, x: f64, y: f64) -> Result<()> {
    // Ryu produce numeri JSON round-trippabili anche per gli estremi di f64.
    writer.write_all(b"[")?;
    serde_json::to_writer(&mut *writer, &x).map_err(|_| {
        format_error(&PublicMessage::Curated(
            "serializzazione JSON della coordinata fallita",
        ))
    })?;
    writer.write_all(b",")?;
    serde_json::to_writer(&mut *writer, &y).map_err(|_| {
        format_error(&PublicMessage::Curated(
            "serializzazione JSON della coordinata fallita",
        ))
    })?;
    writer.write_all(b"]")?;
    Ok(())
}

fn write_line<W: Write>(writer: &mut W, line: &geo_types::LineString<f64>) -> Result<()> {
    writer.write_all(b"[")?;
    for (index, coordinate) in line.0.iter().enumerate() {
        write_separator(writer, index)?;
        write_position(writer, coordinate.x, coordinate.y)?;
    }
    writer.write_all(b"]")?;
    Ok(())
}

fn write_polygon<W: Write>(writer: &mut W, polygon: &geo_types::Polygon<f64>) -> Result<()> {
    writer.write_all(b"[")?;
    write_line(writer, polygon.exterior())?;
    for ring in polygon.interiors() {
        writer.write_all(b",")?;
        write_line(writer, ring)?;
    }
    writer.write_all(b"]")?;
    Ok(())
}

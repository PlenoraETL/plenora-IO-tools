//! Metadati SQL conservabili e normalizzazioni dello schema.
use super::{
    err, geometry_field, sql_err, sqlite_type, Arc, Connection, DataType, Field, LossReport,
    PublicMessage, ResolvedCrs, Result, Schema, SchemaRef, DECLARED_TYPE, PRIMARY_KEY,
    SCHEMA_NORMALIZED,
};

/// Vocabolario chiuso: nessun frammento SQL proveniente dal file entra nel DDL.
pub fn recognized_declared_type(declared: &str) -> Option<&'static str> {
    [
        "BOOLEAN",
        "TINYINT",
        "SMALLINT",
        "MEDIUMINT",
        "INT",
        "INTEGER",
        "FLOAT",
        "DOUBLE",
        "REAL",
        "TEXT",
        "BLOB",
        "DATE",
        "DATETIME",
    ]
    .into_iter()
    .find(|candidate| declared.eq_ignore_ascii_case(candidate))
}

pub fn validate_sqlite_metadata(schema: &Schema) -> Result<()> {
    let mut keys = 0;
    for field in schema.fields() {
        if field.metadata().contains_key("gpkg.identifier")
            || field.metadata().contains_key("gpkg.description")
        {
            return Err(err(&PublicMessage::Curated(
                "identifier e description GeoPackage sono metadati di schema, non di campo",
            )));
        }
        if let Some(declared) = field.metadata().get(DECLARED_TYPE) {
            if recognized_declared_type(declared).is_none()
                || sqlite_declared_to_arrow(declared) != *field.data_type()
            {
                return Err(err(&PublicMessage::Curated(
                    "metadato del tipo SQLite non riconosciuto o incompatibile con il tipo Arrow",
                )));
            }
        }
        if let Some(key) = field.metadata().get(PRIMARY_KEY) {
            keys += 1;
            if key != "true"
                || field.data_type() != &DataType::Int64
                || field.is_nullable()
                || field
                    .metadata()
                    .get(DECLARED_TYPE)
                    .is_none_or(|t| t != "INTEGER")
            {
                return Err(err(&PublicMessage::Curated(
                    "metadato della chiave primaria SQLite incompatibile con il contratto",
                )));
            }
        }
    }
    if keys > 1 {
        return Err(err(&PublicMessage::Curated(
            "GeoPackage: chiave primaria composta non rappresentabile",
        )));
    }
    Ok(())
}

pub fn schema_read_loss(schema: &Schema, layer: u32) -> LossReport {
    let mut loss = LossReport::default();
    if let Some(reasons) = schema.metadata().get("gpkg.schema_normalized") {
        loss.record(SCHEMA_NORMALIZED, 1);
        loss.add_example(plenora_io_core::loss::LossExample {
            category: SCHEMA_NORMALIZED.to_owned(),
            posizione: plenora_io_core::loss::Posizione {
                layer_index: Some(u64::from(layer)),
                field_index: None,
                type_class: None,
            },
            context: [
                ("type", "tipo dichiarato non riconosciuto"),
                (
                    "constraints",
                    "default, vincoli SQL, indici o trigger non ricostruiti",
                ),
                (
                    "identity",
                    "identita' della riga senza chiave primaria nel contratto",
                ),
                (
                    "order",
                    "ordine delle colonne normalizzato: geometria prima, chiave primaria ultima",
                ),
            ]
            .iter()
            .filter(|(key, _)| reasons.split(',').any(|reason| reason == *key))
            .map(|(_, reason)| *reason)
            .collect::<Vec<_>>()
            .join("; "),
        });
    }
    loss
}

pub fn sqlite_declared_to_arrow(t: &str) -> DataType {
    let t = t.to_ascii_uppercase();
    if t == "BOOLEAN" || t.contains("INT") {
        DataType::Int64
    } else if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") {
        DataType::Float64
    } else if t.contains("BLOB") {
        DataType::Binary
    } else {
        DataType::Utf8
    }
}

/// Schema (senza leggere dati) dai tipi dichiarati; attributi = colonne non
/// geometria, inclusa la chiave primaria.
pub struct ReadSchema {
    pub schema: SchemaRef,
    pub attrs: Vec<(String, DataType)>,
    pub properties: Option<plenora_io_core::property_plan::PropertyPlan>,
}

pub fn build_schema(
    conn: &Connection,
    table: &str,
    geom_col: &str,
    crs: &ResolvedCrs,
) -> Result<ReadSchema> {
    let mut stmt = conn
        .prepare(&format!(
            "PRAGMA table_xinfo(\"{}\")",
            table.replace('"', "\"\"")
        ))
        .map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(1)?,         // name
                r.get::<_, String>(2)?,         // declared type
                r.get::<_, i64>(5)?,            // pk
                r.get::<_, i64>(3)?,            // not null
                r.get::<_, Option<String>>(4)?, // default
                r.get::<_, i64>(6)?,            // hidden/generated
            ))
        })
        .map_err(sql_err)?;
    let mut attrs: Vec<(String, DataType)> = Vec::new();
    let mut attribute_fields = Vec::new();
    let mut primary = None;
    let mut normalized = std::collections::BTreeSet::new();
    let mut original_order = Vec::new();
    let mut geometry_nullable = true;
    for r in rows {
        let (name, decl, pk, not_null, default, hidden) = r.map_err(sql_err)?;
        original_order.push(name.clone());
        if default.is_some() || hidden != 0 {
            normalized.insert("constraints");
        }
        // La lettura pagina con `WHERE t.rowid > ?`, dove `rowid` e' l'alias
        // implicito della chiave di riga. Se la tabella dichiara una colonna
        // con quel nome, SQLite risolve l'alias sulla colonna *utente* e la
        // paginazione avviene su valori arbitrari: righe saltate, ripetute, o
        // un cursore che non avanza mai.
        //
        // SQLite ha tre alias per la chiave di riga e sono tutti oscurabili;
        // non esiste una forma non oscurabile a cui ripiegare. L'unica difesa
        // e' rifiutare la tabella, ed e' coerente con la semantica fail-closed
        // del componente: meglio non leggere che leggere righe sbagliate senza
        // dirlo.
        //
        // Il confronto e' senza distinzione di maiuscole perche' SQLite
        // risolve i nomi di colonna in modo case-insensitive.
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "rowid" | "_rowid_" | "oid"
        ) {
            // I nomi di tabella e colonna vengono dal file: sono la forma
            // piu' diretta di testo di payload, e non escono.
            return Err(err(&PublicMessage::Curated(
                "una colonna dichiarata dalla tabella oscura l'alias della chiave di riga usato per la paginazione; il GeoPackage non e' leggibile in modo deterministico",
            )));
        }
        // Il nome di colonna dichiarato in `gpkg_geometry_columns` si
        // confronta come lo risolve `SQLite`, senza distinzione di maiuscole
        // ASCII: un confronto esatto esporrebbe la colonna geometrica una
        // seconda volta, come attributo binario.
        if name.eq_ignore_ascii_case(geom_col) {
            geometry_nullable = not_null == 0;
            continue;
        }
        let dt = sqlite_declared_to_arrow(&decl);
        let mut metadata = std::collections::HashMap::new();
        if let Some(declared) = recognized_declared_type(&decl) {
            metadata.insert(DECLARED_TYPE.to_owned(), declared.to_owned());
        } else {
            normalized.insert("type");
        }
        if pk > 0 {
            if pk != 1 || primary.is_some() || !decl.eq_ignore_ascii_case("INTEGER") {
                return Err(err(&PublicMessage::Curated(
                    "GeoPackage: chiave primaria diversa da un singolo INTEGER non rappresentabile",
                )));
            }
            metadata.insert(PRIMARY_KEY.to_owned(), "true".to_owned());
        }
        let field = Field::new(&name, dt.clone(), not_null == 0 && pk == 0).with_metadata(metadata);
        if pk > 0 {
            primary = Some((name, dt, field));
        } else {
            attrs.push((name, dt));
            attribute_fields.push(field);
        }
    }
    let geometry = crs.id.as_deref().map_or_else(
        || {
            Field::new(geom_col, DataType::Binary, true).with_metadata(
                std::collections::HashMap::from([(
                    "ARROW:extension:name".to_owned(),
                    "geoarrow.wkb".to_owned(),
                )]),
            )
        },
        |id| geometry_field(geom_col, id),
    );
    let mut fields = if geom_col.is_empty() {
        Vec::new()
    } else {
        vec![geometry.with_nullable(geometry_nullable)]
    };
    if let Some((name, dt, field)) = primary {
        attrs.push((name, dt));
        attribute_fields.push(field);
    } else {
        normalized.insert("identity");
    }
    fields.extend(attribute_fields);
    if has_unrepresented_sql(conn, table)? {
        normalized.insert("constraints");
    }
    if original_order
        .iter()
        .map(String::as_str)
        .ne(fields.iter().map(|f| f.name().as_str()))
    {
        normalized.insert("order");
    }
    finish_schema(conn, table, fields, attrs, normalized)
}

fn finish_schema(
    conn: &Connection,
    table: &str,
    fields: Vec<Field>,
    attrs: Vec<(String, DataType)>,
    normalized: std::collections::BTreeSet<&str>,
) -> Result<ReadSchema> {
    let (fields, properties) = super::contract_plan::restore_with_properties(conn, table, fields)?;
    let mut metadata = std::collections::HashMap::new();
    let (identifier, description): (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT identifier, description FROM gpkg_contents WHERE table_name=?1",
            [table],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(sql_err)?;
    for (key, value) in [
        ("gpkg.identifier", identifier),
        ("gpkg.description", description),
    ] {
        if let Some(value) = value {
            metadata.insert(key.to_owned(), value);
        }
    }
    if !normalized.is_empty() {
        metadata.insert(
            "gpkg.schema_normalized".to_owned(),
            normalized.into_iter().collect::<Vec<_>>().join(","),
        );
    }
    Ok(ReadSchema {
        schema: Arc::new(Schema::new_with_metadata(fields, metadata)),
        attrs,
        properties,
    })
}

fn has_unrepresented_sql(conn: &Connection, table: &str) -> Result<bool> {
    let ddl: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1 COLLATE NOCASE",
            [table],
            |r| r.get(0),
        )
        .map_err(sql_err)?;
    // Quoted identifiers, literals and comments are not SQL constraints.
    let tokens = sql_keywords(&ddl);
    let constraints = tokens.iter().any(|word| {
        [
            "CHECK",
            "UNIQUE",
            "REFERENCES",
            "COLLATE",
            "GENERATED",
            "DEFAULT",
            "AUTOINCREMENT",
            "CONFLICT",
            "STRICT",
            "WITHOUT",
            "DESC",
        ]
        .iter()
        .any(|keyword| word.eq_ignore_ascii_case(keyword))
    });
    let indices = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE tbl_name = ?1 COLLATE NOCASE AND type IN ('index', 'trigger'))",
        [table], |r| r.get::<_, bool>(0),
    ).map_err(sql_err)?;
    Ok(constraints || indices)
}

fn sql_keywords(sql: &str) -> Vec<String> {
    let mut chars = sql.chars().peekable();
    let mut words = Vec::new();
    while let Some(c) = chars.next() {
        if matches!(c, '\'' | '"' | '`' | '[') {
            let end = if c == '[' { ']' } else { c };
            while let Some(next) = chars.next() {
                if next == end {
                    if chars.peek() == Some(&end) {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
        } else if c == '-' && chars.peek() == Some(&'-') {
            for next in chars.by_ref() {
                if next == '\n' {
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let mut word = String::from(c);
            while let Some(next) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                word.push(next);
            }
            words.push(word);
        }
    }
    words
}

#[cfg(test)]
#[test]
fn sql_constraint_observation_ignores_quoted_payload_and_comments() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE plain (id INTEGER PRIMARY KEY, \"CHECK\" TEXT, [DEFAULT] TEXT, `UNIQUE` TEXT /* COLLATE */); -- GENERATED\nCREATE TABLE constrained (id INTEGER PRIMARY KEY, value INTEGER CHECK(value > 0));").unwrap();
    assert!(!has_unrepresented_sql(&conn, "plain").unwrap());
    assert!(has_unrepresented_sql(&conn, "constrained").unwrap());
}

pub fn columns_ddl(schema: &Schema, geom_idx: Option<usize>) -> Vec<String> {
    let mut cols_ddl = Vec::new();
    if let Some(geom_idx) = geom_idx {
        let geom_name = schema.field(geom_idx).name();
        cols_ddl.push(format!(
            "\"{}\" BLOB{}",
            geom_name.replace('"', "\"\""),
            if schema.field(geom_idx).is_nullable() {
                ""
            } else {
                " NOT NULL"
            }
        ));
    }
    for (i, f) in schema
        .fields()
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.metadata().contains_key(PRIMARY_KEY))
        .chain(
            schema
                .fields()
                .iter()
                .enumerate()
                .filter(|(_, f)| f.metadata().contains_key(PRIMARY_KEY)),
        )
    {
        if Some(i) == geom_idx {
            continue;
        }
        cols_ddl.push(format!(
            "\"{}\" {}{}{}",
            f.name().replace('"', "\"\""),
            f.metadata()
                .get(DECLARED_TYPE)
                .map_or_else(|| sqlite_type(f.data_type()), String::as_str),
            if f.is_nullable() { "" } else { " NOT NULL" },
            if f.metadata().contains_key(PRIMARY_KEY) {
                " PRIMARY KEY"
            } else {
                ""
            },
        ));
    }
    if let Some(generated) = super::contract_plan::generated_primary_name(schema) {
        cols_ddl.push(format!("\"{generated}\" INTEGER PRIMARY KEY"));
    }
    cols_ddl
}

/// Layer accessories that do not travel in the Arrow contract.
pub fn native_layer_loss(
    conn: &Connection,
    table: &str,
    layer: u64,
    restored_identity: bool,
) -> Result<LossReport> {
    use super::{loss_table, NativeDriver, NativeElement, TransportDirection};
    let mut report = LossReport::default();
    let mut observe = |element, count| {
        loss_table::observe_native(
            &mut report,
            (NativeDriver::Gpkg, TransportDirection::Read),
            element,
            count,
            layer,
            None,
        );
    };
    for (accessory, column, element) in [
        (
            "gpkg_data_columns",
            "table_name",
            NativeElement::DataColumns,
        ),
        ("layer_styles", "f_table_name", NativeElement::Styles),
        ("gpkg_extensions", "table_name", NativeElement::Extensions),
        (
            "gpkg_metadata_reference",
            "table_name",
            NativeElement::LayerMetadata,
        ),
    ] {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [accessory],
                |row| row.get(0),
            )
            .map_err(sql_err)?;
        if exists {
            let sql = format!("SELECT count(*) FROM \"{accessory}\" WHERE \"{column}\" = ?1 OR \"{column}\" IS NULL");
            let sql = if restored_identity && accessory == "gpkg_metadata_reference" {
                "SELECT count(*) FROM gpkg_metadata_reference r JOIN gpkg_metadata m ON m.id=r.md_file_id WHERE (r.table_name=?1 OR r.table_name IS NULL) AND m.md_standard_uri <> 'urn:plenora:gpkg:field-identity:1'".to_owned()
            } else {
                sql
            };
            let count: i64 = conn
                .query_row(&sql, [table], |row| row.get(0))
                .map_err(sql_err)?;
            observe(element, count.unsigned_abs());
        }
    }
    Ok(report)
}

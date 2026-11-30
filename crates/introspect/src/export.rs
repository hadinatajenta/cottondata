use serde::{Deserialize, Serialize};

use crate::{SchemaCatalog, TableKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaSnapshot {
    pub version: u32,
    pub profile: String,
    pub engine: String,
    pub server: String,
    pub database: String,
    pub tables: Vec<SchemaTable>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaTable {
    pub schema: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub row_estimate: Option<u64>,
    pub columns: Vec<SchemaColumn>,
    pub indexes: Vec<SchemaIndex>,
    pub foreign_keys: Vec<SchemaForeignKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaColumn {
    pub name: String,
    pub data_type: String,
    pub column_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub default_expr: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaIndex {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaForeignKey {
    pub constraint: String,
    pub column: String,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_column: String,
    pub update_rule: String,
    pub delete_rule: String,
}

pub fn schema_snapshot(
    catalog: &SchemaCatalog,
    profile: &str,
    engine: &str,
    server: &str,
    database: &str,
) -> SchemaSnapshot {
    let mut tables = catalog
        .schemas()
        .iter()
        .find(|schema| catalog.resolve(schema.name).eq_ignore_ascii_case(database))
        .map(|schema| {
            schema
                .tables
                .iter()
                .map(|table| export_table(catalog, schema_name(catalog, database), table))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    tables.sort_by(|left, right| left.qualified_name.cmp(&right.qualified_name));

    SchemaSnapshot {
        version: 1,
        profile: profile.to_string(),
        engine: engine.to_string(),
        server: server.to_string(),
        database: database.to_string(),
        tables,
    }
}

pub fn schema_table_names(catalog: &SchemaCatalog, database: &str) -> Vec<String> {
    catalog
        .schemas()
        .iter()
        .find(|schema| catalog.resolve(schema.name).eq_ignore_ascii_case(database))
        .map(|schema| {
            schema
                .tables
                .iter()
                .map(|table| catalog.resolve(table.name).to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn schema_name<'a>(catalog: &'a SchemaCatalog, database: &'a str) -> &'a str {
    catalog
        .schemas()
        .iter()
        .find(|schema| catalog.resolve(schema.name).eq_ignore_ascii_case(database))
        .map(|schema| catalog.resolve(schema.name))
        .unwrap_or(database)
}

fn export_table(
    catalog: &SchemaCatalog,
    database: &str,
    table: &crate::TableEntry,
) -> SchemaTable {
    let raw_name = catalog.resolve(table.name);
    let (schema, name) = split_table_name(database, raw_name);
    let detail = table.detail.as_ref();

    let mut columns: Vec<SchemaColumn> = table
        .columns
        .iter()
        .map(|column| SchemaColumn {
            name: catalog.resolve(column.name).to_string(),
            data_type: catalog.resolve(column.data_type).to_string(),
            column_type: catalog.resolve(column.column_type).to_string(),
            nullable: column.is_nullable,
            primary_key: column.is_primary_key,
            auto_increment: column.is_auto_increment,
            default_expr: column.default_expr.clone(),
            comment: column.comment.clone(),
        })
        .collect();
    columns.sort_by(|left, right| left.name.cmp(&right.name));

    let mut indexes: Vec<SchemaIndex> = detail
        .map(|detail| {
            detail
                .indexes
                .iter()
                .map(|index| SchemaIndex {
                    name: index.name.clone(),
                    unique: !index.non_unique,
                    columns: index.columns.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    indexes.sort_by(|left, right| left.name.cmp(&right.name));

    let mut foreign_keys: Vec<SchemaForeignKey> = detail
        .map(|detail| {
            detail
                .foreign_keys
                .iter()
                .map(|key| SchemaForeignKey {
                    constraint: key.constraint_name.clone(),
                    column: key.column_name.clone(),
                    ref_schema: key.ref_schema.clone(),
                    ref_table: key.ref_table.clone(),
                    ref_column: key.ref_column.clone(),
                    update_rule: key.update_rule.clone(),
                    delete_rule: key.delete_rule.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    foreign_keys.sort_by(|left, right| left.constraint.cmp(&right.constraint));

    SchemaTable {
        schema,
        name,
        qualified_name: raw_name.to_string(),
        kind: table_kind(table.kind).to_string(),
        row_estimate: detail.and_then(|detail| detail.row_estimate),
        columns,
        indexes,
        foreign_keys,
    }
}

fn split_table_name(database: &str, table: &str) -> (String, String) {
    match table.split_once('.') {
        Some((schema, name)) => (schema.to_string(), name.to_string()),
        None => (database.to_string(), table.to_string()),
    }
}

fn table_kind(kind: TableKind) -> &'static str {
    match kind {
        TableKind::BaseTable => "base_table",
        TableKind::View => "view",
    }
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;

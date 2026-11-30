use super::{schema_snapshot, schema_table_names};
use crate::SchemaCatalog;
use cottondata_driver::{
    ColumnSummary, SchemaObjects, SchemaSummary, TableKind, TableSummary,
};

fn column(name: &str, data_type: &str, column_type: &str, primary_key: bool) -> ColumnSummary {
    ColumnSummary {
        name: name.to_string(),
        data_type: data_type.to_string(),
        column_type: column_type.to_string(),
        is_primary_key: primary_key,
        is_nullable: false,
        is_auto_increment: false,
        default_expr: None,
        comment: None,
    }
}

fn catalog(database: &str, table: &str, columns: Vec<ColumnSummary>) -> SchemaCatalog {
    let mut catalog = SchemaCatalog::new();
    catalog.apply_schemas(vec![SchemaSummary {
        name: database.to_string(),
        default_collation: None,
        is_system: false,
    }]);
    catalog.apply_schema_objects(
        database,
        SchemaObjects {
            tables: vec![TableSummary {
                name: table.to_string(),
                kind: TableKind::BaseTable,
                columns,
            }],
            routines: Vec::new(),
        },
    );
    catalog
}

#[test]
fn exports_mysql_table_with_database_schema() {
    let catalog = catalog(
        "mms",
        "tbl_merchant",
        vec![
            column("mid", "varchar", "varchar(32)", true),
            column("npwp", "varchar", "varchar(20)", false),
        ],
    );

    let snapshot = schema_snapshot(&catalog, "mysql-mms", "mysql", "db.local", "mms");

    assert_eq!(snapshot.version, 1);
    assert_eq!(snapshot.profile, "mysql-mms");
    assert_eq!(snapshot.engine, "mysql");
    assert_eq!(snapshot.database, "mms");
    assert_eq!(snapshot.tables.len(), 1);
    assert_eq!(snapshot.tables[0].schema, "mms");
    assert_eq!(snapshot.tables[0].name, "tbl_merchant");
    assert_eq!(snapshot.tables[0].qualified_name, "tbl_merchant");
    assert_eq!(snapshot.tables[0].columns[0].data_type, "varchar");
    assert_eq!(snapshot.tables[0].columns[0].column_type, "varchar(32)");
}

#[test]
fn exports_sql_server_table_with_owner_schema() {
    let catalog = catalog(
        "CRM",
        "dbo.tbl_merchant",
        vec![
            column("mid", "nvarchar", "nvarchar(32)", true),
            column("is_active", "bit", "bit", false),
        ],
    );

    let snapshot = schema_snapshot(&catalog, "mssql-crm", "sql_server", "mssql.local", "CRM");

    assert_eq!(snapshot.engine, "sql_server");
    assert_eq!(snapshot.tables[0].schema, "dbo");
    assert_eq!(snapshot.tables[0].name, "tbl_merchant");
    assert_eq!(snapshot.tables[0].qualified_name, "dbo.tbl_merchant");
    assert_eq!(
        snapshot.tables[0]
            .columns
            .iter()
            .find(|column| column.name == "is_active")
            .map(|column| column.column_type.as_str()),
        Some("bit")
    );
    assert_eq!(
        schema_table_names(&catalog, "crm"),
        vec!["dbo.tbl_merchant".to_string()]
    );
}

#[test]
fn schema_snapshot_round_trips_through_json() {
    let catalog = catalog(
        "mms",
        "tbl_merchant",
        vec![column("mid", "varchar", "varchar(32)", true)],
    );
    let snapshot = schema_snapshot(&catalog, "mysql-mms", "mysql", "db.local", "mms");
    let encoded = serde_json::to_string(&snapshot).expect("serialize");
    let decoded: super::SchemaSnapshot = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(snapshot, decoded);
}

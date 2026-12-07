use cottondata_core::{
    ConnectionEndpoint, DatabaseEngine, EnvironmentTag, ServerProfile, TlsMode,
    DEFAULT_GRID_BUDGET_BYTES, MAX_SOCKETS_PER_SERVER,
};
use cottondata_driver::{install_tls_crypto_provider, DatabaseSession, QueryOutcome};
use cottondata_grid::{export_csv, export_json_array, export_json_lines, export_sql_inserts};
use cottondata_introspect::export::{schema_snapshot, schema_table_names};
use cottondata_introspect::SchemaCatalog;
use cottondata_mssql::MssqlSession;
use cottondata_mysql::MySqlSession;
use cottondata_sql::{analyze_statement, split_statements, UnsafeDmlKind};
use cottondata_storage::AppStorage;
use mimalloc::MiMalloc;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return;
    }

    install_tls_crypto_provider();
    if let Err(err) = run(&args) {
        eprintln!("error: {err}");
        process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let mut storage = AppStorage::open_default().map_err(|e| e.to_string())?;
    let mut registry = storage.load_registry().map_err(|e| e.to_string())?;

    match args[0].as_str() {
        "doctor" => {
            println!("CottonData CLI v{}", env!("CARGO_PKG_VERSION"));
            println!("Engine:       MySQL + SQL Server (pure Rust + rustls/tiberius)");
            println!("Server Cap:   {} / {} slots configured", registry.count(), registry.max_servers());
            println!("Socket Cap:   max {MAX_SOCKETS_PER_SERVER} sockets per server");
            println!("Grid Budget:  {} MiB LRU ceiling", DEFAULT_GRID_BUDGET_BYTES / (1024 * 1024));
            println!("Allocator:    mimalloc");
            println!("Data Dir:     {}", storage.data_dir().display());
            Ok(())
        }
        "servers" => {
            let sub = args.get(1).map(|s| s.as_str()).unwrap_or("list");
            match sub {
                "list" => {
                    if registry.count() == 0 {
                        println!("No MySQL servers configured (0/{} slots).", registry.max_servers());
                        return Ok(());
                    }
                    println!("Configured MySQL servers ({}/{}):", registry.count(), registry.max_servers());
                    for slot in registry.iter() {
                        let ro = if slot.profile.read_only { " [RO]" } else { "" };
                        let ssh = if slot.profile.ssh.enabled { " [SSH]" } else { "" };
                        println!(
                            "  {}  {:<20} {:<24} engine={:<12} user={:<12} env={}{}{}",
                            slot.slot_id,
                            slot.profile.name,
                            slot.profile.endpoint.display_address(),
                            slot.profile.engine.label(),
                            slot.profile.username,
                            slot.profile.env_display_label(),
                            ro,
                            ssh,
                        );
                    }
                    Ok(())
                }
                "add" => {
                    if args.len() < 5 {
                        return Err("Usage: cottondata-cli servers add <name> <host[:port]> <user> [schema] [--engine mysql|mssql] [--prod|--staging|--dev] [--ro]".into());
                    }
                    let name = &args[2];
                    let engine = parse_engine(&args[5..])?;
                    let (host, port) = parse_host_port(&args[3], engine.default_port())?;
                    let user = &args[4];
                    let mut profile = ServerProfile::new_local(name, host, port, user);
                    profile.engine = engine;
                    let mut skip_next = false;
                    for extra in &args[5..] {
                        if skip_next {
                            skip_next = false;
                            continue;
                        }
                        match extra.as_str() {
                            "--engine" => skip_next = true,
                            "--prod" => profile.environment = EnvironmentTag::Production,
                            "--staging" => profile.environment = EnvironmentTag::Staging,
                            "--dev" => profile.environment = EnvironmentTag::Development,
                            "--ro" => profile.read_only = true,
                            "--tls-disabled" => profile.tls = TlsMode::Disabled,
                            "--tls-required" => profile.tls = TlsMode::Required,
                            s if !s.starts_with('-') => profile.default_schema = Some(s.to_string()),
                            _ => {}
                        }
                    }
                    profile.validate().map_err(|e| e.to_string())?;
                    let engine_label = profile.engine.label().to_string();
                    let slot_id = registry.add(profile).map_err(|e| e.to_string())?;
                    storage.save_registry(&registry).map_err(|e| e.to_string())?;
                    println!("Added {engine_label} server in slot {slot_id} ({}/{} used).", registry.count(), registry.max_servers());
                    Ok(())
                }
                "remove" => {
                    let target = args
                        .get(2)
                        .ok_or_else(|| "Usage: cottondata-cli servers remove <name-or-slot>".to_string())?;
                    let slot_id = find_slot(&registry, target)?;
                    let removed = registry.remove(slot_id).map_err(|e| e.to_string())?;
                    storage.delete_password(&removed.profile.id);
                    storage.save_registry(&registry).map_err(|e| e.to_string())?;
                    println!("Removed server '{}' from slot {slot_id}.", removed.profile.name);
                    Ok(())
                }
                other => Err(format!("Unknown servers subcommand '{other}'")),
            }
        }
        "test" => {
            let target = args.get(1).ok_or("Usage: cottondata-cli test <server>")?;
            let slot_id = find_slot(&registry, target)?;
            let profile = registry.get(slot_id).unwrap().profile.clone();
            let password = resolve_password(&mut storage, &profile.id);
            let session = connect_session(&profile, password.as_deref())?;
            let rt = session.runtime();
            println!(
                "Connected to '{}' ({}) — {} {} | conn_id={} | tz={} | explain_analyze={}",
                profile.name,
                profile.endpoint.display_address(),
                profile.engine.label(),
                rt.version,
                rt.connection_id,
                rt.time_zone,
                rt.supports_explain_analyze()
            );
            Ok(())
        }
        "schemas" => {
            let target = args.get(1).ok_or("Usage: cottondata-cli schemas <server>")?;
            let slot_id = find_slot(&registry, target)?;
            let profile = registry.get(slot_id).unwrap().profile.clone();
            let password = resolve_password(&mut storage, &profile.id);
            let mut session = connect_session(&profile, password.as_deref())?;
            let mut catalog = SchemaCatalog::new();
            catalog
                .introspect_l0(&mut *session)
                .map_err(|e| e.to_string())?;
            for s in catalog.schemas() {
                let tag = if s.is_system { " [system]" } else { "" };
                println!("{}{}", catalog.resolve(s.name), tag);
            }
            Ok(())
        }
        "schema" => {
            if args.len() < 2 {
                return Err("Usage: cottondata-cli schema <server> [--database <name>] [--detail] [--format json|text] [--out <path>]".into());
            }
            let target = &args[1];
            let mut database: Option<String> = None;
            let mut detail = false;
            let mut format = String::from("text");
            let mut out: Option<PathBuf> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--database" | "--schema" if i + 1 < args.len() => {
                        database = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--detail" => {
                        detail = true;
                        i += 1;
                    }
                    "--format" if i + 1 < args.len() => {
                        format = args[i + 1].clone();
                        i += 2;
                    }
                    "--out" if i + 1 < args.len() => {
                        out = Some(PathBuf::from(&args[i + 1]));
                        i += 2;
                    }
                    other => return Err(format!("Unknown schema option '{other}'")),
                }
            }
            if format != "json" && format != "text" {
                return Err(format!("Unknown schema format '{format}'"));
            }

            let slot_id = find_slot(&registry, target)?;
            let profile = registry.get(slot_id).unwrap().profile.clone();
            let password = resolve_password(&mut storage, &profile.id);
            let mut session = connect_session(&profile, password.as_deref())?;
            let mut catalog = SchemaCatalog::new();
            catalog
                .introspect_l0(&mut *session)
                .map_err(|e| e.to_string())?;

            let database = match database.or_else(|| profile.default_schema.clone()) {
                Some(value) => value,
                None => {
                    let available: Vec<String> = catalog
                        .schemas()
                        .iter()
                        .filter(|schema| !schema.is_system)
                        .map(|schema| catalog.resolve(schema.name).to_string())
                        .collect();
                    return Err(format!(
                        "missing --database; available: {}",
                        available.join(", ")
                    ));
                }
            };

            catalog
                .introspect_schema_l1(&mut *session, &database)
                .map_err(|e| e.to_string())?;

            let mut warnings = Vec::new();
            if detail {
                for table in schema_table_names(&catalog, &database) {
                    if let Err(error) =
                        catalog.introspect_table_l2(&mut *session, &database, &table)
                    {
                        warnings.push(format!("{table}: {error}"));
                    }
                }
            }

            let snapshot = schema_snapshot(
                &catalog,
                &profile.name,
                engine_key(profile.engine),
                &profile.endpoint.display_address(),
                &database,
            );
            let json = serde_json::to_string_pretty(&snapshot).map_err(|e| e.to_string())?;

            if format == "json" {
                if let Some(path) = &out {
                    write_output(path, &json)?;
                    println!("Written {} ({} tables).", path.display(), snapshot.tables.len());
                } else {
                    println!("{json}");
                }
            } else {
                println!("CottonData Schema Export");
                println!("  Engine     {}", profile.engine.label());
                println!("  Server     {}", profile.name);
                println!("  Database   {database}");
                println!("  Tables     {}", snapshot.tables.len());
                println!(
                    "  Columns    {}",
                    snapshot
                        .tables
                        .iter()
                        .map(|table| table.columns.len())
                        .sum::<usize>()
                );
                println!(
                    "  Detail     {}",
                    if detail {
                        "indexes + foreign keys"
                    } else {
                        "columns only"
                    }
                );
                if let Some(path) = &out {
                    write_output(path, &json)?;
                    println!("  Written    {}", path.display());
                }
            }

            for warning in warnings {
                eprintln!("warning: {warning}");
            }
            Ok(())
        }
        "query" => {
            if args.len() < 3 {
                return Err("Usage: cottondata-cli query <server> <sql> [--limit N] [--format csv|jsonl|json|sql] [--allow-write] [--allow-unsafe-write]".into());
            }
            let target = &args[1];
            let sql = &args[2];
            let mut limit = 500u32;
            let mut format = "csv".to_string();
            let mut is_write_allowed = false;
            let mut allow_unsafe_write = false;
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--allow-write" {
                    is_write_allowed = true;
                    i += 1;
                } else if args[i] == "--allow-unsafe-write" {
                    allow_unsafe_write = true;
                    i += 1;
                } else if args[i] == "--limit" && i + 1 < args.len() {
                    limit = args[i + 1].parse().unwrap_or(500);
                    i += 2;
                } else if args[i] == "--format" && i + 1 < args.len() {
                    format = args[i + 1].clone();
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let slot_id = find_slot(&registry, target)?;
            let mut profile = registry.get(slot_id).unwrap().profile.clone();
            profile.read_only = profile.read_only || !is_write_allowed;
            if !profile.read_only {
                check_cli_unsafe_dml(sql, allow_unsafe_write)?;
            }
            let password = resolve_password(&mut storage, &profile.id);
            let mut session = connect_session(&profile, password.as_deref())?;
            let outcome = session
                .execute_sql(sql, limit)
                .map_err(|e| e.to_string())?;
            let mut stdout = io::stdout().lock();
            match outcome {
                QueryOutcome::Rows(page) => {
                    match format.as_str() {
                        "jsonl" => export_json_lines(&page, &mut stdout),
                        "json" => export_json_array(&page, &mut stdout),
                        "sql" => export_sql_inserts(&page, "result", &mut stdout),
                        _ => export_csv(&page, &mut stdout),
                    }
                    .map_err(|e| e.to_string())?;
                    stdout.flush().map_err(|e| e.to_string())?;
                }
                QueryOutcome::Affected {
                    affected_rows,
                    elapsed_ms,
                    ..
                } => {
                    writeln!(stdout, "OK ({affected_rows} rows affected, {elapsed_ms} ms)")
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
        other => Err(format!("Unknown command '{other}'. Run `cottondata-cli --help`.")),
    }
}

fn find_slot(
    registry: &cottondata_core::ServerRegistry,
    query: &str,
) -> Result<cottondata_core::ServerSlotId, String> {
    if let Ok(num) = query.trim_start_matches('#').parse::<usize>() {
        if (1..=cottondata_core::SERVER_SLOT_CAPACITY).contains(&num) {
            let id = cottondata_core::ServerSlotId::new(num - 1).unwrap();
            if registry.get(id).is_some() {
                return Ok(id);
            }
        }
    }
    registry
        .iter()
        .find(|s| s.profile.name.eq_ignore_ascii_case(query) || s.profile.id == query)
        .map(|s| s.slot_id)
        .ok_or_else(|| format!("Server '{query}' not found"))
}

fn parse_engine(args: &[String]) -> Result<DatabaseEngine, String> {
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--engine" {
            let value = args
                .get(index + 1)
                .ok_or_else(|| "missing value after --engine".to_string())?;
            return match value.to_ascii_lowercase().as_str() {
                "mysql" => Ok(DatabaseEngine::MySql),
                "mssql" | "sqlserver" | "sql_server" => Ok(DatabaseEngine::SqlServer),
                other => Err(format!("unsupported engine '{other}'")),
            };
        }
        index += 1;
    }
    Ok(DatabaseEngine::MySql)
}

fn parse_host_port(spec: &str, default_port: u16) -> Result<(String, u16), String> {
    if spec.starts_with('[') {
        if let Some((host, port)) = spec.rsplit_once("]:") {
            let parsed = port
                .parse::<u16>()
                .map_err(|_| format!("Invalid port in '{spec}'"))?;
            return Ok((format!("{host}]"), parsed));
        }
        return Ok((spec.to_string(), default_port));
    }
    if let Some((host, port)) = spec.rsplit_once(':') {
        if !host.is_empty() && !port.is_empty() {
            let parsed = port
                .parse::<u16>()
                .map_err(|_| format!("Invalid port in '{spec}'"))?;
            return Ok((host.to_string(), parsed));
        }
    }
    Ok((spec.to_string(), default_port))
}

fn connect_session(
    profile: &ServerProfile,
    password: Option<&str>,
) -> Result<Box<dyn DatabaseSession>, String> {
    match profile.engine {
        DatabaseEngine::MySql => Ok(Box::new(
            MySqlSession::connect(profile, password).map_err(|error| error.to_string())?,
        )),
        DatabaseEngine::SqlServer => Ok(Box::new(
            MssqlSession::connect(profile, password).map_err(|error| error.to_string())?,
        )),
        other => Err(format!(
            "{} is not supported by cottondata-cli yet",
            other.label()
        )),
    }
}

fn engine_key(engine: DatabaseEngine) -> &'static str {
    match engine {
        DatabaseEngine::MySql => "mysql",
        DatabaseEngine::SqlServer => "sql_server",
        _ => "unknown",
    }
}

fn write_output(path: &PathBuf, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
    }
    fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
}

fn resolve_password(storage: &mut AppStorage, profile_id: &str) -> Option<String> {
    env::var("COTTONDATA_PASSWORD")
        .ok()
        .or_else(|| storage.get_password(profile_id))
}

fn print_usage() {
    println!(
        "CottonData CLI - Featherweight MySQL and SQL Server client (up to {} servers)\n\n\
         USAGE:\n  \
           cottondata-cli doctor\n  \
           cottondata-cli servers list\n  \
           cottondata-cli servers add <name> <host[:port]> <user> [schema] [--engine mysql|mssql] [--prod|--staging|--dev] [--ro]\n  \
           cottondata-cli servers remove <name-or-slot>\n  \
           cottondata-cli test <server>\n  \
           cottondata-cli schemas <server>\n  \
           cottondata-cli schema <server> [--database <name>] [--detail] [--format json|text] [--out <path>]\n  \
           cottondata-cli query <server> <sql> [--limit 500] [--format csv|jsonl|json|sql] [--allow-write] [--allow-unsafe-write]\n\n\
         Tip: Pass password via macOS Keychain (saved in GUI) or COTTONDATA_PASSWORD env var.\n\
         `query` is read-only unless --allow-write is given; a server slot marked Read-Only stays read-only.\n\
         UPDATE/DELETE without a WHERE clause also requires --allow-unsafe-write.",
        cottondata_core::SERVER_SLOT_CAPACITY
    );
}

fn check_cli_unsafe_dml(sql: &str, allow_unsafe_write: bool) -> Result<(), String> {
    if allow_unsafe_write {
        return Ok(());
    }
    for stmt in split_statements(sql) {
        let safety = analyze_statement(stmt.sql);
        if let Some(kind) = safety.unsafe_dml {
            let verb = match kind {
                UnsafeDmlKind::UpdateWithoutWhere => "UPDATE",
                UnsafeDmlKind::DeleteWithoutWhere => "DELETE",
            };
            let target = safety
                .affected_table
                .as_deref()
                .map(|t| format!(" on `{t}`"))
                .unwrap_or_default();
            return Err(format!(
                "Safety guard blocked {verb}{target} without a WHERE condition. Add a WHERE clause or pass --allow-unsafe-write."
            ));
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _endpoint_check(e: &ConnectionEndpoint) -> String {
    e.display_address()
}

#[cfg(test)]
mod tests {
    use super::{check_cli_unsafe_dml, parse_engine, parse_host_port};
    use cottondata_core::DatabaseEngine;

    #[test]
    fn parses_supported_engines() {
        assert_eq!(
            parse_engine(&[String::from("--engine"), String::from("mysql")]).unwrap(),
            DatabaseEngine::MySql
        );
        assert_eq!(
            parse_engine(&[String::from("--engine"), String::from("mssql")]).unwrap(),
            DatabaseEngine::SqlServer
        );
        assert_eq!(
            parse_engine(&[String::from("--engine"), String::from("sqlserver")]).unwrap(),
            DatabaseEngine::SqlServer
        );
        assert_eq!(parse_engine(&[]).unwrap(), DatabaseEngine::MySql);
    }

    #[test]
    fn uses_engine_default_port_when_missing() {
        assert_eq!(
            parse_host_port("db.local", 1433).unwrap(),
            (String::from("db.local"), 1433)
        );
        assert_eq!(
            parse_host_port("db.local:1555", 1433).unwrap(),
            (String::from("db.local"), 1555)
        );
        assert_eq!(
            parse_host_port("[::1]", 1433).unwrap(),
            (String::from("[::1]"), 1433)
        );
        assert!(parse_host_port("db.local:not-a-port", 1433).is_err());
    }

    #[test]
    fn blocks_unqualified_update_and_delete_without_unsafe_flag() {
        assert!(check_cli_unsafe_dml("UPDATE users SET active = 0", false).is_err());
        assert!(check_cli_unsafe_dml("DELETE FROM users", false).is_err());
        assert!(check_cli_unsafe_dml("UPDATE users SET active = 0 WHERE id = 1", false).is_ok());
        assert!(check_cli_unsafe_dml("DELETE FROM users WHERE id = 1", false).is_ok());
        assert!(check_cli_unsafe_dml("UPDATE users SET active = 0", true).is_ok());
    }
}

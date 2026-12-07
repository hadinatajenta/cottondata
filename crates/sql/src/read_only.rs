use crate::lexer::{split_statements, tokenize, TokenKind};
use crate::safety::analyze_statement;

const FORBIDDEN_WORDS: &[&str] = &[
    "ALTER", "ANALYZE", "BACKUP", "BULK", "CALL", "CREATE", "DBCC", "DELETE", "DROP", "DUMPFILE",
    "EXEC", "EXECUTE", "FLUSH", "GLOBAL", "GRANT", "HANDLER", "INSERT", "INSTALL", "INTO", "KILL",
    "LOAD", "MERGE", "OPENROWSET", "OPTIMIZE", "OUTFILE", "PERSIST", "PERSIST_ONLY", "PURGE",
    "RENAME", "REPAIR", "RESET", "RESTORE", "REVOKE", "SHUTDOWN", "SP_CONFIGURE", "SP_EXECUTESQL",
    "TRUNCATE", "UNINSTALL", "UPDATE", "XP_CMDSHELL",
];

const FORBIDDEN_SET_WORDS: &[&str] = &[
    "DEFAULT_TRANSACTION_READ_ONLY",
    "PASSWORD",
    "ROLE",
    "SQL_LOG_BIN",
    "TRANSACTION",
    "TRANSACTION_READ_ONLY",
    "TX_READ_ONLY",
];

pub fn find_read_only_violation(sql: &str) -> Option<String> {
    if let Some(word) = find_forbidden_word(sql, FORBIDDEN_WORDS) {
        return Some(format!("keyword {word} is not allowed"));
    }
    if has_executable_comment(sql) {
        return Some("MySQL executable comments (/*! ... */) are not allowed".into());
    }
    if has_ambiguous_quote_escape(sql) {
        return Some("backslash-escaped quotes are ambiguous across engines and are not allowed".into());
    }
    split_statements(sql)
        .iter()
        .find_map(|statement| find_statement_violation(statement.sql))
}

fn find_statement_violation(statement_sql: &str) -> Option<String> {
    if !analyze_statement(statement_sql).allowed_in_read_only() {
        let leading_keyword = first_keyword(statement_sql).unwrap_or_default();
        return Some(format!("{leading_keyword} statements are not allowed"));
    }
    let is_set_statement = first_keyword(statement_sql).as_deref() == Some("SET");
    if !is_set_statement {
        return None;
    }
    find_forbidden_word(statement_sql, FORBIDDEN_SET_WORDS)
        .map(|word| format!("SET {word} is not allowed"))
}

fn find_forbidden_word(sql: &str, forbidden_words: &[&str]) -> Option<String> {
    sql.split(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_uppercase)
        .find(|word| forbidden_words.contains(&word.as_str()))
}

fn first_keyword(sql: &str) -> Option<String> {
    tokenize(sql)
        .into_iter()
        .find(|token| !matches!(token.kind, TokenKind::Whitespace | TokenKind::Comment) && token.text != "(")
        .map(|token| token.text.to_ascii_uppercase())
}

fn has_executable_comment(sql: &str) -> bool {
    tokenize(sql).iter().any(|token| {
        token.kind == TokenKind::Comment && (token.text.starts_with("/*!") || token.text.starts_with("/*M!"))
    })
}

fn has_ambiguous_quote_escape(sql: &str) -> bool {
    tokenize(sql).iter().any(|token| {
        token.kind == TokenKind::StringLiteral && (token.text.contains("\\'") || token.text.contains("\\\""))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_blocked(sql: &str) -> bool {
        find_read_only_violation(sql).is_some()
    }

    #[test]
    fn allows_plain_reads() {
        assert!(!is_blocked("SELECT kodepos, kota FROM tbl_postal_code WHERE kota = 'Bandung' LIMIT 1"));
        assert!(!is_blocked("SELECT REPLACE(name, 'a', 'b') FROM t"));
        assert!(!is_blocked("SELECT updated_at, is_deleted FROM tbl_merchant"));
        assert!(!is_blocked("WITH recent AS (SELECT id FROM t) SELECT * FROM recent"));
        assert!(!is_blocked("SHOW TABLES"));
        assert!(!is_blocked("DESCRIBE tbl_merchant"));
        assert!(!is_blocked("EXPLAIN SELECT * FROM t"));
        assert!(!is_blocked("SET NAMES utf8mb4"));
        assert!(!is_blocked("USE mms; SELECT 1"));
    }

    #[test]
    fn blocks_destructive_statements() {
        assert!(is_blocked("DELETE FROM tbl_merchant WHERE id = 1"));
        assert!(is_blocked("DROP TABLE tbl_merchant"));
        assert!(is_blocked("TRUNCATE tbl_merchant"));
        assert!(is_blocked("UPDATE tbl_merchant SET status = 1 WHERE id = 1"));
        assert!(is_blocked("FLUSH TABLES"));
        assert!(is_blocked("FLUSH PRIVILEGES"));
        assert!(is_blocked("ALTER TABLE t ADD COLUMN c INT"));
        assert!(is_blocked("INSERT INTO t VALUES (1)"));
        assert!(is_blocked("REPLACE INTO t VALUES (1)"));
        assert!(is_blocked("CALL refresh_cache()"));
        assert!(is_blocked("EXEC sp_who"));
        assert!(is_blocked("delete from t"));
    }

    #[test]
    fn blocks_writes_hidden_after_a_read() {
        assert!(is_blocked("SELECT 1; DROP TABLE t"));
        assert!(is_blocked("SELECT 1;\nDELETE FROM t WHERE id = 1;"));
        assert!(is_blocked("SELECT 1; FLUSH TABLES"));
        assert!(is_blocked("SELECT 1; HELP 'x'; SHUTDOWN"));
    }

    #[test]
    fn blocks_writes_hidden_in_comments_or_strings() {
        assert!(is_blocked("/*!50000 DROP TABLE t */"));
        assert!(is_blocked("/*!50000 SELECT 1 */"));
        assert!(is_blocked("SELECT 'a\\'; DROP TABLE t; --'"));
        assert!(is_blocked("SELECT [it's] FROM t; DROP TABLE t; --'"));
    }

    #[test]
    fn blocks_select_that_writes() {
        assert!(is_blocked("SELECT * INTO backup_table FROM t"));
        assert!(is_blocked("SELECT * FROM t INTO OUTFILE '/tmp/t.csv'"));
        assert!(is_blocked("WITH x AS (SELECT 1) MERGE INTO t USING x ON 1 = 1"));
        assert!(is_blocked("EXPLAIN ANALYZE DELETE FROM t"));
    }

    #[test]
    fn blocks_session_settings_that_lift_protection() {
        assert!(is_blocked("SET SESSION TRANSACTION READ WRITE"));
        assert!(is_blocked("SET GLOBAL read_only = 0"));
        assert!(is_blocked("SET PERSIST max_connections = 1"));
        assert!(is_blocked("SET PASSWORD = 'x'"));
        assert!(is_blocked("SET default_transaction_read_only = off"));
    }

    #[test]
    fn reports_the_offending_keyword() {
        let violation = find_read_only_violation("SELECT 1; TRUNCATE t").unwrap_or_default();
        assert!(violation.contains("TRUNCATE"));
    }
}

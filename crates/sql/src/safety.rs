use crate::lexer::{tokenize, Token, TokenKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteClass {
    ReadOnly,
    SessionControl,
    DataMutation,
    SchemaMutation,
    Destructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsafeDmlKind {
    UpdateWithoutWhere,
    DeleteWithoutWhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhereClauseStatus {
    Missing,
    Empty { where_end_byte: usize },
    Present,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSafety {
    pub class: WriteClass,
    pub warning: Option<String>,
    pub affected_table: Option<String>,
    pub unsafe_dml: Option<UnsafeDmlKind>,
}

impl StatementSafety {
    pub fn allowed_in_read_only(&self) -> bool {
        matches!(self.class, WriteClass::ReadOnly | WriteClass::SessionControl)
    }
}

pub fn is_explainable_statement(sql: &str) -> bool {
    let first = tokenize(sql)
        .into_iter()
        .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment) && t.text != "(")
        .map(|t| t.text.to_ascii_uppercase());
    matches!(
        first.as_deref(),
        Some("SELECT" | "TABLE" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "WITH")
    )
}

pub fn analyze_statement(sql: &str) -> StatementSafety {
    let tokens: Vec<_> = tokenize(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();

    let first_idx = tokens.iter().position(|t| t.text != "(").unwrap_or(0);
    if tokens.is_empty() || first_idx >= tokens.len() {
        return StatementSafety {
            class: WriteClass::ReadOnly,
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        };
    }

    let first = tokens[first_idx].text.to_ascii_uppercase();
    let second = tokens.get(first_idx + 1).map(|t| t.text.to_ascii_uppercase());

    if first == "WITH" {
        if let Some(main_idx) = find_main_verb_after_with(&tokens, first_idx) {
            let main_verb = tokens[main_idx].text.to_ascii_uppercase();
            return match main_verb.as_str() {
                "UPDATE" => analyze_update(&tokens, main_idx),
                "DELETE" => analyze_delete(&tokens, main_idx),
                "INSERT" | "REPLACE" | "MERGE" => StatementSafety {
                    class: WriteClass::DataMutation,
                    warning: None,
                    affected_table: None,
                    unsafe_dml: None,
                },
                _ => StatementSafety {
                    class: WriteClass::ReadOnly,
                    warning: None,
                    affected_table: None,
                    unsafe_dml: None,
                },
            };
        }
        let has_mutation = tokens.iter().any(|t| {
            matches!(t.kind, TokenKind::Keyword | TokenKind::Identifier)
                && matches!(
                    t.text.to_ascii_uppercase().as_str(),
                    "INSERT" | "UPDATE" | "DELETE" | "REPLACE" | "MERGE"
                )
        });
        return StatementSafety {
            class: if has_mutation {
                WriteClass::DataMutation
            } else {
                WriteClass::ReadOnly
            },
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        };
    }

    match first.as_str() {
        "SELECT" | "SHOW" | "DESCRIBE" | "DESC" | "EXPLAIN" | "HELP" | "TABLE" | "VALUES" => StatementSafety {
            class: WriteClass::ReadOnly,
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        },
        "USE" | "SET" | "START" | "BEGIN" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" => StatementSafety {
            class: WriteClass::SessionControl,
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        },
        "UPDATE" => analyze_update(&tokens, first_idx),
        "DELETE" => analyze_delete(&tokens, first_idx),
        "DROP" | "TRUNCATE" => {
            let target = tokens
                .iter()
                .skip(first_idx + 1)
                .find(|t| {
                    !matches!(
                        t.text.to_ascii_uppercase().as_str(),
                        "TABLE" | "DATABASE" | "SCHEMA" | "VIEW" | "IF" | "EXISTS" | "TEMPORARY"
                    )
                })
                .map(|t| strip_ident_quotes(t.text).to_string());
            StatementSafety {
                class: WriteClass::Destructive,
                warning: Some(format!("Destructive {first} statement detected.")),
                affected_table: target,
                unsafe_dml: None,
            }
        }
        "CREATE" | "ALTER" | "RENAME" => {
            let target = tokens
                .iter()
                .skip(first_idx + 2)
                .find(|t| !matches!(t.text.to_ascii_uppercase().as_str(), "IF" | "NOT" | "EXISTS"))
                .map(|t| strip_ident_quotes(t.text).to_string());
            let warning = if first == "ALTER"
                && tokens.iter().any(|t| t.text.eq_ignore_ascii_case("DROP"))
            {
                Some("ALTER TABLE with DROP removes columns or indexes permanently.".into())
            } else {
                None
            };
            StatementSafety {
                class: WriteClass::SchemaMutation,
                warning,
                affected_table: target,
                unsafe_dml: None,
            }
        }
        "INSERT" | "REPLACE" | "LOAD" | "CALL" => {
            let table = if first == "INSERT" || first == "REPLACE" {
                tokens
                    .iter()
                    .position(|t| t.text.eq_ignore_ascii_case("INTO"))
                    .and_then(|idx| read_qualified_table(&tokens, idx + 1))
                    .or_else(|| read_qualified_table(&tokens, first_idx + 1))
            } else {
                None
            };
            StatementSafety {
                class: WriteClass::DataMutation,
                warning: None,
                affected_table: table,
                unsafe_dml: None,
            }
        }
        "KILL" => StatementSafety {
            class: if second.as_deref() == Some("QUERY") {
                WriteClass::SessionControl
            } else {
                WriteClass::Destructive
            },
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        },
        _ => StatementSafety {
            class: WriteClass::DataMutation,
            warning: None,
            affected_table: None,
            unsafe_dml: None,
        },
    }
}

/// Computes the byte offset and text replacement (relative to `stmt_sql`) needed
/// to add or complete a `WHERE` clause on an unqualified `UPDATE`/`DELETE`.
/// Returns `Some((insert_byte, replacement, cursor_byte_after))` when `WHERE` is missing or empty.
pub fn where_fix_for_statement(stmt_sql: &str) -> Option<(usize, &'static str, usize)> {
    let tokens: Vec<_> = tokenize(stmt_sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let first_idx = tokens.iter().position(|t| t.text != "(")?;
    let verb_idx = if tokens[first_idx].text.eq_ignore_ascii_case("WITH") {
        find_main_verb_after_with(&tokens, first_idx)?
    } else {
        first_idx
    };
    let is_dml = tokens[verb_idx].text.eq_ignore_ascii_case("UPDATE")
        || tokens[verb_idx].text.eq_ignore_ascii_case("DELETE");
    if !is_dml {
        return None;
    }

    match inspect_where_clause(&tokens, verb_idx) {
        WhereClauseStatus::Present => None,
        WhereClauseStatus::Empty { where_end_byte } => {
            if stmt_sql.get(where_end_byte..)?.starts_with(char::is_whitespace) {
                Some((where_end_byte + 1, "", where_end_byte + 1))
            } else {
                Some((where_end_byte, " ", where_end_byte + 1))
            }
        }
        WhereClauseStatus::Missing => {
            let insert_at = where_insertion_byte(&tokens, verb_idx);
            Some((insert_at, " WHERE ", insert_at + " WHERE ".len()))
        }
    }
}

fn analyze_update(tokens: &[Token<'_>], verb_idx: usize) -> StatementSafety {
    let table = extract_update_table(tokens, verb_idx);
    let where_status = inspect_where_clause(tokens, verb_idx);
    let warning = match where_status {
        WhereClauseStatus::Present => None,
        WhereClauseStatus::Empty { .. } => {
            Some("UPDATE has an empty WHERE clause and will modify every row in the table.".into())
        }
        WhereClauseStatus::Missing => {
            Some("UPDATE without WHERE clause will modify every row in the table.".into())
        }
    };
    let unsafe_dml = warning.as_ref().map(|_| UnsafeDmlKind::UpdateWithoutWhere);
    StatementSafety {
        class: if warning.is_some() {
            WriteClass::Destructive
        } else {
            WriteClass::DataMutation
        },
        warning,
        affected_table: table,
        unsafe_dml,
    }
}

fn analyze_delete(tokens: &[Token<'_>], verb_idx: usize) -> StatementSafety {
    let table = extract_delete_table(tokens, verb_idx);
    let where_status = inspect_where_clause(tokens, verb_idx);
    let warning = match where_status {
        WhereClauseStatus::Present => None,
        WhereClauseStatus::Empty { .. } => {
            Some("DELETE has an empty WHERE clause and will remove every row in the table.".into())
        }
        WhereClauseStatus::Missing => {
            Some("DELETE without WHERE clause will remove every row in the table.".into())
        }
    };
    let unsafe_dml = warning.as_ref().map(|_| UnsafeDmlKind::DeleteWithoutWhere);
    StatementSafety {
        class: if warning.is_some() {
            WriteClass::Destructive
        } else {
            WriteClass::DataMutation
        },
        warning,
        affected_table: table,
        unsafe_dml,
    }
}

fn find_main_verb_after_with(tokens: &[Token<'_>], with_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, tok) in tokens.iter().enumerate().skip(with_idx + 1) {
        if tok.text == "(" {
            depth += 1;
        } else if tok.text == ")" {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && matches!(tok.kind, TokenKind::Keyword | TokenKind::Identifier) {
            let upper = tok.text.to_ascii_uppercase();
            if matches!(
                upper.as_str(),
                "SELECT" | "TABLE" | "VALUES" | "INSERT" | "REPLACE" | "UPDATE" | "DELETE" | "MERGE"
            ) {
                return Some(i);
            }
        }
    }
    None
}

fn inspect_where_clause(tokens: &[Token<'_>], verb_idx: usize) -> WhereClauseStatus {
    let mut depth = 0usize;
    for i in (verb_idx + 1)..tokens.len() {
        let tok = &tokens[i];
        if tok.text == "(" {
            depth += 1;
        } else if tok.text == ")" {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && matches!(tok.kind, TokenKind::Keyword | TokenKind::Identifier)
            && tok.text.eq_ignore_ascii_case("WHERE")
        {
            return match tokens.get(i + 1) {
                None => WhereClauseStatus::Empty {
                    where_end_byte: tok.end,
                },
                Some(next)
                    if next.text == ";"
                        || (matches!(next.kind, TokenKind::Keyword | TokenKind::Identifier)
                            && is_trailing_dml_clause(next.text)) =>
                {
                    WhereClauseStatus::Empty {
                        where_end_byte: tok.end,
                    }
                }
                Some(_) => WhereClauseStatus::Present,
            };
        }
    }
    WhereClauseStatus::Missing
}

fn where_insertion_byte(tokens: &[Token<'_>], verb_idx: usize) -> usize {
    let mut depth = 0usize;
    let mut prev_end = tokens.last().map(|t| t.end).unwrap_or(0);
    for i in (verb_idx + 1)..tokens.len() {
        let tok = &tokens[i];
        if tok.text == "(" {
            depth += 1;
        } else if tok.text == ")" {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && (tok.text == ";"
                || (matches!(tok.kind, TokenKind::Keyword | TokenKind::Identifier)
                    && is_trailing_dml_clause(tok.text)))
        {
            return tokens.get(i - 1).map(|t| t.end).unwrap_or(tok.start);
        }
        prev_end = tok.end;
    }
    prev_end
}

fn is_trailing_dml_clause(word: &str) -> bool {
    matches!(
        word.to_ascii_uppercase().as_str(),
        "ORDER"
            | "GROUP"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "FETCH"
            | "RETURNING"
            | "OUTPUT"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "FOR"
            | "WINDOW"
            | "OPTION"
            | "INTO"
    )
}

fn extract_update_table(tokens: &[Token<'_>], verb_idx: usize) -> Option<String> {
    let mut i = verb_idx + 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.text.eq_ignore_ascii_case("TOP") {
            i = skip_top_clause(tokens, i);
            continue;
        }
        if matches!(
            tok.text.to_ascii_uppercase().as_str(),
            "LOW_PRIORITY" | "IGNORE" | "OR" | "ABORT" | "FAIL" | "ROLLBACK" | "REPLACE" | "ONLY"
        ) {
            i += 1;
            continue;
        }
        return read_qualified_table(tokens, i);
    }
    None
}

fn extract_delete_table(tokens: &[Token<'_>], verb_idx: usize) -> Option<String> {
    let mut depth = 0usize;
    for i in (verb_idx + 1)..tokens.len() {
        let tok = &tokens[i];
        if tok.text == "(" {
            depth += 1;
        } else if tok.text == ")" {
            depth = depth.saturating_sub(1);
        } else if depth == 0
            && matches!(tok.kind, TokenKind::Keyword | TokenKind::Identifier)
            && tok.text.eq_ignore_ascii_case("FROM")
        {
            let mut target_idx = i + 1;
            if tokens
                .get(target_idx)
                .is_some_and(|t| t.text.eq_ignore_ascii_case("ONLY"))
            {
                target_idx += 1;
            }
            return read_qualified_table(tokens, target_idx);
        }
    }

    let mut i = verb_idx + 1;
    while i < tokens.len() {
        let tok = &tokens[i];
        if tok.text.eq_ignore_ascii_case("TOP") {
            i = skip_top_clause(tokens, i);
            continue;
        }
        if matches!(
            tok.text.to_ascii_uppercase().as_str(),
            "LOW_PRIORITY" | "QUICK" | "IGNORE" | "ONLY"
        ) {
            i += 1;
            continue;
        }
        return read_qualified_table(tokens, i);
    }
    None
}

fn skip_top_clause(tokens: &[Token<'_>], top_idx: usize) -> usize {
    let mut i = top_idx + 1;
    if tokens.get(i).is_some_and(|t| t.text == "(") {
        let mut d = 1usize;
        i += 1;
        while i < tokens.len() && d > 0 {
            if tokens[i].text == "(" {
                d += 1;
            } else if tokens[i].text == ")" {
                d -= 1;
            }
            i += 1;
        }
    } else if i < tokens.len() {
        i += 1;
    }
    if tokens.get(i).is_some_and(|t| t.text.eq_ignore_ascii_case("PERCENT")) {
        i += 1;
    }
    i
}

fn read_qualified_table(tokens: &[Token<'_>], idx: usize) -> Option<String> {
    let first = tokens.get(idx)?;
    if !matches!(
        first.kind,
        TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword
    ) {
        return None;
    }
    let first_clean = strip_ident_quotes(first.text);
    if tokens.get(idx + 1).is_some_and(|t| t.text == ".") {
        if let Some(second) = tokens.get(idx + 2) {
            if matches!(
                second.kind,
                TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword
            ) {
                let second_clean = strip_ident_quotes(second.text);
                if tokens.get(idx + 3).is_some_and(|t| t.text == ".") {
                    if let Some(third) = tokens.get(idx + 4) {
                        if matches!(
                            third.kind,
                            TokenKind::Identifier | TokenKind::QuotedIdentifier | TokenKind::Keyword
                        ) {
                            return Some(format!(
                                "{first_clean}.{second_clean}.{}",
                                strip_ident_quotes(third.text)
                            ));
                        }
                    }
                }
                return Some(format!("{first_clean}.{second_clean}"));
            }
        }
    }
    Some(first_clean.to_string())
}

fn strip_ident_quotes(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_unqualified_update_and_delete() {
        let upd = analyze_statement("UPDATE users SET active = 0");
        assert_eq!(upd.class, WriteClass::Destructive);
        assert_eq!(upd.unsafe_dml, Some(UnsafeDmlKind::UpdateWithoutWhere));
        assert!(upd.warning.is_some());
        assert_eq!(upd.affected_table.as_deref(), Some("users"));

        let safe_upd = analyze_statement("UPDATE users SET active = 0 WHERE id = 42");
        assert_eq!(safe_upd.class, WriteClass::DataMutation);
        assert_eq!(safe_upd.unsafe_dml, None);
        assert!(safe_upd.warning.is_none());

        let del = analyze_statement("DELETE FROM users");
        assert_eq!(del.class, WriteClass::Destructive);
        assert_eq!(del.unsafe_dml, Some(UnsafeDmlKind::DeleteWithoutWhere));
        assert_eq!(del.affected_table.as_deref(), Some("users"));

        let del_limit = analyze_statement("DELETE FROM users LIMIT 10");
        assert_eq!(del_limit.class, WriteClass::Destructive);
        assert_eq!(del_limit.unsafe_dml, Some(UnsafeDmlKind::DeleteWithoutWhere));

        let sel = analyze_statement("SELECT * FROM users");
        assert!(sel.allowed_in_read_only());
        assert!(!safe_upd.allowed_in_read_only());

        let union_sel = analyze_statement("(SELECT 1) UNION (SELECT 2)");
        assert!(union_sel.allowed_in_read_only());
        assert!(analyze_statement("TABLE users").allowed_in_read_only());
        assert!(is_explainable_statement("SELECT * FROM users"));
        assert!(is_explainable_statement("(SELECT 1) UNION (SELECT 2)"));
        assert!(!is_explainable_statement("SHOW CREATE TABLE merchant_data"));
        assert!(!is_explainable_statement("EXPLAIN SELECT 1"));
    }

    #[test]
    fn ignores_subquery_and_cte_where_when_outer_dml_lacks_where() {
        let subq_upd = analyze_statement("UPDATE users SET role = (SELECT role FROM defaults WHERE id = 1)");
        assert_eq!(subq_upd.class, WriteClass::Destructive);
        assert_eq!(subq_upd.unsafe_dml, Some(UnsafeDmlKind::UpdateWithoutWhere));

        let cte_del = analyze_statement("WITH old_rows AS (SELECT id FROM users WHERE active = 0) DELETE FROM users");
        assert_eq!(cte_del.class, WriteClass::Destructive);
        assert_eq!(cte_del.unsafe_dml, Some(UnsafeDmlKind::DeleteWithoutWhere));
        assert_eq!(cte_del.affected_table.as_deref(), Some("users"));

        let cte_safe = analyze_statement(
            "WITH old_rows AS (SELECT id FROM users WHERE active = 0) DELETE FROM users WHERE id IN (SELECT id FROM old_rows)",
        );
        assert_eq!(cte_safe.class, WriteClass::DataMutation);
        assert_eq!(cte_safe.unsafe_dml, None);
    }

    #[test]
    fn flags_empty_where_clause_and_computes_smart_where_insertion() {
        let empty_upd = analyze_statement("UPDATE users SET active = 0 WHERE");
        assert_eq!(empty_upd.class, WriteClass::Destructive);
        assert_eq!(empty_upd.unsafe_dml, Some(UnsafeDmlKind::UpdateWithoutWhere));

        let empty_with_limit = analyze_statement("DELETE FROM users WHERE LIMIT 5");
        assert_eq!(empty_with_limit.class, WriteClass::Destructive);
        assert_eq!(empty_with_limit.unsafe_dml, Some(UnsafeDmlKind::DeleteWithoutWhere));

        let sql = "DELETE FROM users ORDER BY id LIMIT 10";
        let (pos, rep, cursor) = where_fix_for_statement(sql).expect("fix");
        let mut patched = sql.to_string();
        patched.replace_range(pos..pos, rep);
        assert_eq!(patched, "DELETE FROM users WHERE  ORDER BY id LIMIT 10");
        assert_eq!(cursor, "DELETE FROM users WHERE ".len());
    }
}

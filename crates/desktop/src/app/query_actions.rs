use super::params_modal::ParamModalState;
use super::query_tab::{QueryTab, MAX_APPENDED_ROWS};
use super::{
    CottonDataApp, FlaggedUnsafeDml, ImpactCountStatus, PendingDiscardAction, UnsafeDmlGuardState,
};
use crate::worker::SlotCmd;
use cottondata_core::{ServerSlotId, SqlDialect, DEFAULT_PAGE_SIZE, UNLIMITED_ROWS};
use cottondata_grid::{format_keyset_literal, KeysetSeek, SortDirection};
use cottondata_sql::{
    analyze_statement, build_paginated_query, build_sorted_query, can_auto_paginate,
    extract_params_for_statements, has_explicit_row_limit, query_param_fingerprint,
    split_statements, statement_at_offset, where_fix_for_statement,
};

impl CottonDataApp {
    pub(super) fn single_pk_for_table(&self, slot: ServerSlotId, schema: &str, table: &str) -> Option<String> {
        let catalog = self.catalogs[slot.index()].as_ref()?;
        let pks = catalog.primary_keys_for(schema, table);
        (pks.len() == 1).then(|| pks[0].clone())
    }

    pub(super) fn effective_tab_limit(&self, tab_idx: usize) -> u32 {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return DEFAULT_PAGE_SIZE;
        };
        if let Some(limit) = tab.row_limit {
            return limit;
        }
        tab.slot
            .or(self.active_slot)
            .and_then(|s| self.registry.get(s))
            .map(|sl| sl.profile.page_size)
            .unwrap_or(DEFAULT_PAGE_SIZE)
    }

    pub(super) fn effective_tab_batch_size(&self, tab_idx: usize) -> u32 {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return DEFAULT_PAGE_SIZE;
        };
        if tab.bound_table.is_some() {
            return tab.filter_sort.page_size.max(20);
        }
        let limit = self.effective_tab_limit(tab_idx);
        if limit == UNLIMITED_ROWS {
            tab.loaded_batch_size.max(DEFAULT_PAGE_SIZE)
        } else {
            limit.max(20)
        }
    }

    pub(super) fn can_load_more_for_tab(&self, tab_idx: usize) -> bool {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return false;
        };
        let Some(page) = &tab.page else {
            return false;
        };
        if !page.has_more_rows || page.row_count >= MAX_APPENDED_ROWS {
            return false;
        }
        if tab.bound_table.is_some() {
            return true;
        }
        let dialect = self.slot_dialect(tab.slot.or(self.active_slot));
        if let (Some((_, col_name, dir)), Some(base_sql)) = (&tab.console_sort, &tab.console_base_sql) {
            if tab.console_sorted_indices.is_none()
                && build_sorted_query(dialect, base_sql, col_name, *dir == SortDirection::Desc, 1, 0).is_some()
            {
                return true;
            }
        }
        can_auto_paginate(dialect, &page.executed_sql)
    }

    pub(super) fn build_active_tab_keyset_seek(&self, dialect: SqlDialect) -> Option<KeysetSeek> {
        let tab = self.tabs.get(self.active_tab_idx)?;
        let (pk_col, direction) = tab.loaded_keyset_order.as_ref()?;
        let page = tab.page.as_ref()?;
        if page.row_count == 0 {
            return None;
        }
        let col_idx = page.columns.iter().position(|col| {
            col.sql_column_name().eq_ignore_ascii_case(pk_col) || col.name.eq_ignore_ascii_case(pk_col)
        })?;
        let last_row = page.row_count - 1;
        if page.is_null(last_row, col_idx) || page.cell_truncated_bytes(last_row, col_idx).is_some() {
            return None;
        }
        let raw = page.cell_str(last_row, col_idx)?;
        let last_value_sql = format_keyset_literal(dialect, &page.columns[col_idx], raw)?;
        Some(KeysetSeek {
            column: pk_col.clone(),
            direction: *direction,
            last_value_sql,
        })
    }

    pub(super) fn open_table_tab(&mut self, slot: ServerSlotId, schema: String, table: String) {
        let existing_tab = self.tabs.iter().position(|tab| {
            tab.slot == Some(slot)
                && tab.filter_sort.where_clause.trim().is_empty()
                && tab
                    .bound_table
                    .as_ref()
                    .is_some_and(|(bound_schema, bound_table)| bound_schema == &schema && bound_table == &table)
        });
        if let Some(idx) = existing_tab {
            self.activate_tab(idx);
            self.ensure_table_detail_loaded(slot, &schema, &table);
            return;
        }
        self.open_filtered_table_tab(slot, schema, table, String::new());
    }

    pub(super) fn open_filtered_table_tab(
        &mut self,
        slot: ServerSlotId,
        schema: String,
        table: String,
        where_clause: String,
    ) {
        let page_size = self
            .registry
            .get(slot)
            .map(|s| s.profile.page_size)
            .unwrap_or(DEFAULT_PAGE_SIZE);
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let dialect = self.slot_dialect(Some(slot));
        let single_pk = self.single_pk_for_table(slot, &schema, &table);
        let mut tab = QueryTab::new_table(id, slot, dialect, schema.clone(), table.clone(), page_size);
        if !where_clause.trim().is_empty() {
            tab.filter_sort.where_clause = where_clause;
        }
        tab.loaded_keyset_order = single_pk.clone().map(|pk| (pk, SortDirection::Asc));
        tab.sql = tab.filter_sort.build_select_sql_with_default_order(
            dialect,
            &schema,
            &table,
            single_pk.as_deref(),
        );
        let filter_sort = tab.filter_sort.clone();
        tab.last_requested_filter = filter_sort.clone();
        self.tabs.push(tab);
        self.active_tab_idx = self.tabs.len() - 1;
        self.hub.send(
            slot,
            SlotCmd::LoadTablePage {
                tab_id: id,
                schema: schema.clone(),
                table: table.clone(),
                filter_sort,
                default_order_column: single_pk,
                keyset_seek: None,
            },
        );
        self.ensure_table_detail_loaded(slot, &schema, &table);
        self.persist_sessions_now();
    }

    pub(super) fn request_execute_active_tab(&mut self, run_all: bool) {
        if self.tabs[self.active_tab_idx].has_any_unsaved_changes() {
            self.unsaved_guard_modal = Some(PendingDiscardAction::RunQuery(run_all));
            return;
        }
        self.execute_active_tab(run_all);
    }

    pub(super) fn request_rerun_active_query_unlimited(&mut self) {
        if self.tabs[self.active_tab_idx].has_any_unsaved_changes() {
            self.unsaved_guard_modal = Some(PendingDiscardAction::RunQueryUnlimited);
            return;
        }
        self.rerun_active_query_unlimited();
    }

    pub(super) fn rerun_active_query_unlimited(&mut self) {
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return;
        };
        if tab.is_running || tab.is_loading_more {
            return;
        }
        let Some(slot) = tab.slot.or(self.active_slot) else {
            self.notify_error("Add and connect a server first.");
            return;
        };
        let Some(sql) = tab
            .page
            .as_ref()
            .map(|page| page.executed_sql.clone())
            .filter(|sql| !sql.trim().is_empty())
        else {
            return;
        };
        let tab_id = tab.id;
        self.tabs[self.active_tab_idx].last_load_was_table_page = false;
        self.clear_toast();
        self.dispatch_statements(slot, tab_id, vec![sql], UNLIMITED_ROWS);
    }

    pub(super) fn request_load_more_active_tab(&mut self) {
        let tab_idx = self.active_tab_idx;
        let Some(tab) = self.tabs.get(tab_idx) else {
            return;
        };
        if tab.is_running || tab.is_loading_more || !tab.mutator.inserted_rows().is_empty() {
            return;
        }
        let Some(slot) = tab.slot.or(self.active_slot) else {
            return;
        };
        let Some(page) = &tab.page else {
            return;
        };
        if !page.has_more_rows || page.row_count >= MAX_APPENDED_ROWS {
            return;
        }

        let dialect = self.slot_dialect(Some(slot));
        let remaining_cap = MAX_APPENDED_ROWS.saturating_sub(page.row_count);
        let batch_size = self
            .effective_tab_batch_size(tab_idx)
            .min(remaining_cap.min(u32::MAX as usize) as u32)
            .max(1);
        let fetch_limit = batch_size.saturating_add(1);

        let next_sql = if let Some((schema, table)) = &tab.bound_table {
            if let Some(seek) = self.build_active_tab_keyset_seek(dialect) {
                tab.filter_sort
                    .build_keyset_select_sql(dialect, schema, table, &seek, fetch_limit)
            } else {
                let offset = tab.filter_sort.offset().saturating_add(page.row_count as u64);
                let default_order = tab.loaded_keyset_order.as_ref().map(|(col, _)| col.as_str());
                tab.filter_sort
                    .build_offset_select_sql(dialect, schema, table, default_order, fetch_limit, offset)
            }
        } else if let (Some((_, col_name, dir)), Some(base_sql)) = (&tab.console_sort, &tab.console_base_sql) {
            if tab.console_sorted_indices.is_none() {
                match build_sorted_query(
                    dialect,
                    base_sql,
                    col_name,
                    *dir == SortDirection::Desc,
                    fetch_limit,
                    page.row_count as u64,
                ) {
                    Some(sql) => sql,
                    None => return,
                }
            } else {
                match build_paginated_query(dialect, &page.executed_sql, fetch_limit, page.row_count as u64) {
                    Some(sql) => sql,
                    None => return,
                }
            }
        } else {
            match build_paginated_query(dialect, &page.executed_sql, fetch_limit, page.row_count as u64) {
                Some(sql) => sql,
                None => return,
            }
        };

        let tab = &mut self.tabs[tab_idx];
        tab.is_loading_more = true;
        tab.scroll_fetch_failed = false;
        let tab_id = tab.id;
        self.hub.send(
            slot,
            SlotCmd::FetchMoreRows {
                tab_id,
                sql: next_sql,
                max_rows: batch_size,
            },
        );
    }

    pub(super) fn execute_active_tab(&mut self, run_all: bool) {
        let max_rows = self.effective_tab_limit(self.active_tab_idx);
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        if tab.is_running || tab.is_loading_more {
            tab.last_status_msg = "A query is already running on this tab. Stop it or wait for it to finish".into();
            return;
        }
        let slot = tab.slot.or(self.active_slot);
        let Some(slot) = slot else {
            self.notify_error("Add and connect a server first.");
            return;
        };
        tab.slot = Some(slot);
        self.clear_toast();
        let tab = &mut self.tabs[self.active_tab_idx];

        let mut executed_stmt_spans: Vec<(usize, usize)> = Vec::new();
        let statements: Vec<String> = if run_all {
            split_statements(&tab.sql)
                .into_iter()
                .filter_map(|s| {
                    let trimmed = s.sql.trim();
                    if trimmed.is_empty() {
                        return None;
                    }
                    let start = trimmed_span_start(&tab.sql, s.start, s.end);
                    let end = trimmed_span_end(&tab.sql, start, s.end);
                    executed_stmt_spans.push((start, end));
                    Some(s.sql.to_string())
                })
                .collect()
        } else if let Some((start, end)) = tab.selection_byte_range {
            let safe_start = start.min(tab.sql.len());
            let safe_end = end.min(tab.sql.len());
            if safe_start < safe_end
                && tab.sql.is_char_boundary(safe_start)
                && tab.sql.is_char_boundary(safe_end)
            {
                let selected = &tab.sql[safe_start..safe_end];
                let split: Vec<String> = split_statements(selected)
                    .into_iter()
                    .filter_map(|s| {
                        let trimmed = s.sql.trim();
                        if trimmed.is_empty() {
                            return None;
                        }
                        let st = trimmed_span_start(&tab.sql, safe_start + s.start, safe_start + s.end);
                        let en = trimmed_span_end(&tab.sql, st, safe_start + s.end);
                        executed_stmt_spans.push((st, en));
                        Some(s.sql.to_string())
                    })
                    .collect();
                if split.is_empty() && !selected.trim().is_empty() {
                    let st = trimmed_span_start(&tab.sql, safe_start, safe_end);
                    let en = trimmed_span_end(&tab.sql, st, safe_end);
                    executed_stmt_spans.push((st, en));
                    vec![selected.trim().to_string()]
                } else {
                    split
                }
            } else {
                Vec::new()
            }
        } else if let Some(stmt) = statement_at_offset(&tab.sql, tab.cursor_byte) {
            if stmt.sql.trim().is_empty() {
                Vec::new()
            } else {
                let st = trimmed_span_start(&tab.sql, stmt.start, stmt.end);
                let en = trimmed_span_end(&tab.sql, st, stmt.end);
                executed_stmt_spans.push((st, en));
                vec![stmt.sql.to_string()]
            }
        } else {
            let single = tab.sql.trim().to_string();
            if single.is_empty() {
                Vec::new()
            } else {
                let st = trimmed_span_start(&tab.sql, 0, tab.sql.len());
                let en = trimmed_span_end(&tab.sql, st, tab.sql.len());
                executed_stmt_spans.push((st, en));
                vec![single]
            }
        };

        if statements.is_empty() {
            return;
        }
        tab.last_executed_span = executed_stmt_spans.first().copied();
        tab.last_executed_stmt_spans = executed_stmt_spans;
        tab.server_diagnostic = None;
        tab.quick_fix_popover_byte = None;
        let tab_id = tab.id;
        let params = extract_params_for_statements(&statements, self.slot_dialect(Some(slot)));
        if !params.is_empty() {
            let fingerprint = query_param_fingerprint(&statements.join("\n"));
            let saved = self.param_history.get(&fingerprint);
            self.param_modal = Some(ParamModalState::new(
                slot,
                tab_id,
                max_rows,
                fingerprint,
                statements,
                params,
                saved,
            ));
            return;
        }
        self.dispatch_statements(slot, tab_id, statements, max_rows);
    }

    pub(super) fn dispatch_statements(
        &mut self,
        slot: ServerSlotId,
        tab_id: u64,
        statements: Vec<String>,
        max_rows: u32,
    ) {
        if statements.is_empty() {
            return;
        }
        let (is_read_only, is_production) = self
            .registry
            .get(slot)
            .map(|s| (s.profile.read_only, s.profile.is_production()))
            .unwrap_or((false, false));
        let guard_enabled = !is_read_only && (self.sessions_store.confirm_unsafe_dml || is_production);
        if guard_enabled {
            let mut flagged = collect_flagged_unsafe_dml(&statements);
            if !flagged.is_empty() {
                self.unsafe_dml_check_seq += 1;
                let check_id = self.unsafe_dml_check_seq;
                let dialect = self.slot_dialect(Some(slot));
                let active_schema = self
                    .registry
                    .get(slot)
                    .and_then(|s| s.runtime.as_ref())
                    .and_then(|r| r.current_schema.clone());
                let mut count_queries = Vec::new();
                for item in &mut flagged {
                    if let Some(table_ref) = item.table.as_deref() {
                        let (schema_guess, table_only) = match table_ref.rsplit_once('.') {
                            Some((s, t)) => (Some(s), t),
                            None => (active_schema.as_deref(), table_ref),
                        };
                        let estimate = schema_guess
                            .and_then(|s| self.cached_table_detail(slot, s, table_only))
                            .and_then(|d| d.row_estimate);
                        item.impact = ImpactCountStatus::Checking { estimate };
                        count_queries.push((
                            item.stmt_index,
                            build_impact_count_sql(dialect, table_ref, active_schema.as_deref()),
                        ));
                    } else {
                        item.impact = ImpactCountStatus::Unavailable;
                    }
                }
                if !count_queries.is_empty() {
                    self.hub.send(
                        slot,
                        SlotCmd::CountImpactedRows {
                            check_id,
                            queries: count_queries,
                        },
                    );
                }
                self.unsafe_dml_guard_modal = Some(UnsafeDmlGuardState {
                    check_id,
                    slot,
                    tab_id,
                    statements,
                    max_rows,
                    flagged,
                });
                return;
            }
        }
        self.dispatch_statements_confirmed(slot, tab_id, statements, max_rows);
    }

    pub(super) fn dispatch_statements_confirmed(
        &mut self,
        slot: ServerSlotId,
        tab_id: u64,
        statements: Vec<String>,
        max_rows: u32,
    ) {
        if statements.is_empty() {
            return;
        }
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.is_running = true;
            tab.is_loading_more = false;
            tab.scroll_fetch_failed = false;
            tab.loaded_keyset_order = None;
            tab.reset_console_sort();
            tab.console_base_sql = None;
            tab.loaded_batch_size = if max_rows == UNLIMITED_ROWS {
                DEFAULT_PAGE_SIZE
            } else {
                max_rows.max(20)
            };
            if statements.len() > 1 {
                tab.last_status_msg = format!("Executing {} statements…", statements.len());
            } else {
                tab.last_status_msg = "Executing query…".into();
            }
        }
        self.tabs[self.active_tab_idx].last_load_was_table_page = false;
        if statements.len() > 1 {
            self.hub.send(
                slot,
                SlotCmd::ExecuteScript {
                    tab_id,
                    statements,
                    max_rows,
                },
            );
        } else {
            let sql = statements.into_iter().next().unwrap_or_default();
            let effective_max_rows = if max_rows != UNLIMITED_ROWS && has_explicit_row_limit(&sql) {
                UNLIMITED_ROWS
            } else {
                max_rows
            };
            self.hub.send(
                slot,
                SlotCmd::ExecuteSql {
                    tab_id,
                    sql,
                    max_rows: effective_max_rows,
                },
            );
        }
        self.persist_sessions_now();
    }

    pub(super) fn focus_and_insert_where_in_tab(
        &mut self,
        ctx: &eframe::egui::Context,
        tab_id: u64,
        stmt_span: Option<(usize, usize)>,
        now_secs: f64,
    ) {
        let Some(tab_idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return;
        };
        let slot = self.tabs[tab_idx].slot.or(self.active_slot);
        let dialect = self.slot_dialect(slot);
        self.active_tab_idx = tab_idx;
        let tab = &mut self.tabs[tab_idx];
        let (lo, hi) = stmt_span.unwrap_or_else(|| {
            statement_at_offset(&tab.sql, tab.cursor_byte)
                .map(|s| (s.start, s.end))
                .unwrap_or((0, tab.sql.len()))
        });
        insert_where_in_statement_span(tab, dialect, lo, hi, now_secs);
        let editor_id = eframe::egui::Id::new(("sql_editor_text", tab.id));
        ctx.memory_mut(|m| m.request_focus(editor_id));
    }
}

pub(super) fn build_impact_count_sql(
    dialect: SqlDialect,
    table_ref: &str,
    active_schema: Option<&str>,
) -> String {
    let quoted = if table_ref.contains('.') {
        table_ref
            .split('.')
            .map(|part| dialect.quote_ident(part))
            .collect::<Vec<_>>()
            .join(".")
    } else if let Some(schema) = active_schema.filter(|s| !s.is_empty()) {
        dialect.qualified_table(schema, table_ref)
    } else {
        dialect.quote_ident(table_ref)
    };
    format!("SELECT COUNT(*) FROM {quoted}")
}

pub(super) fn collect_flagged_unsafe_dml(statements: &[String]) -> Vec<FlaggedUnsafeDml> {
    statements
        .iter()
        .enumerate()
        .filter_map(|(idx, stmt)| {
            let safety = analyze_statement(stmt);
            safety.unsafe_dml.map(|kind| FlaggedUnsafeDml {
                stmt_index: idx + 1,
                kind,
                table: safety.affected_table,
                sql: stmt.trim().to_string(),
                impact: ImpactCountStatus::Unavailable,
            })
        })
        .collect()
}

pub(super) fn insert_where_in_statement_span(
    tab: &mut QueryTab,
    dialect: SqlDialect,
    span_start: usize,
    span_end: usize,
    now_secs: f64,
) -> bool {
    let mut lo = span_start.min(tab.sql.len());
    let mut hi = span_end.min(tab.sql.len()).max(lo);
    while lo > 0 && !tab.sql.is_char_boundary(lo) {
        lo -= 1;
    }
    while hi < tab.sql.len() && !tab.sql.is_char_boundary(hi) {
        hi += 1;
    }
    let Some((rel_insert, replacement, rel_cursor)) = where_fix_for_statement(&tab.sql[lo..hi]) else {
        return false;
    };
    if !replacement.is_empty() {
        tab.undo_stack.record_before_edit(
            &tab.sql,
            tab.cursor_byte,
            tab.selection_byte_range,
            now_secs,
            true,
        );
        let abs_insert = lo + rel_insert;
        let old_sql = tab.sql.clone();
        tab.sql.insert_str(abs_insert, replacement);
        tab.fold_state.on_doc_edit(&old_sql, abs_insert, 0, replacement);
        tab.invalidate_stale_exec_state_on_edit();
    }
    let abs_cursor = lo + rel_cursor;
    tab.fold_state.unfold_enclosing_byte(&tab.sql, dialect, abs_cursor);
    tab.cursor_byte = abs_cursor;
    tab.selection_byte_range = None;
    tab.pending_cursor_range = Some((abs_cursor, abs_cursor));
    tab.show_sql_editor = true;
    true
}

fn trimmed_span_start(sql: &str, start: usize, end: usize) -> usize {
    let lo = start.min(sql.len());
    let hi = end.min(sql.len()).max(lo);
    sql[lo..hi]
        .find(|c: char| !c.is_whitespace())
        .map(|off| lo + off)
        .unwrap_or(lo)
}

fn trimmed_span_end(sql: &str, start: usize, end: usize) -> usize {
    let lo = start.min(sql.len());
    let hi = end.min(sql.len()).max(lo);
    sql[lo..hi]
        .rfind(|c: char| !c.is_whitespace())
        .map(|off| {
            let ch_len = sql[lo + off..].chars().next().map_or(1, char::len_utf8);
            lo + off + ch_len
        })
        .unwrap_or(hi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cottondata_sql::UnsafeDmlKind;

    #[test]
    fn collects_only_unsafe_update_and_delete_statements() {
        let stmts = vec![
            "SELECT * FROM users".to_string(),
            "UPDATE users SET active = 0".to_string(),
            "UPDATE users SET active = 1 WHERE id = 5".to_string(),
            "DELETE FROM logs".to_string(),
            "DELETE FROM logs WHERE id < 10".to_string(),
        ];
        let flagged = collect_flagged_unsafe_dml(&stmts);
        assert_eq!(flagged.len(), 2);
        assert_eq!(flagged[0].stmt_index, 2);
        assert_eq!(flagged[0].kind, UnsafeDmlKind::UpdateWithoutWhere);
        assert_eq!(flagged[0].table.as_deref(), Some("users"));
        assert_eq!(flagged[1].stmt_index, 4);
        assert_eq!(flagged[1].kind, UnsafeDmlKind::DeleteWithoutWhere);
        assert_eq!(flagged[1].table.as_deref(), Some("logs"));
    }

    #[test]
    fn inserts_where_in_active_statement_span_and_positions_cursor() {
        let mut tab = QueryTab::new_console(1, None);
        tab.sql = "SELECT 1;\nUPDATE users SET active = 0;".to_string();
        let start = tab.sql.find("UPDATE").unwrap();
        let end = tab.sql.len();
        assert!(insert_where_in_statement_span(&mut tab, SqlDialect::MySql, start, end, 1.0));
        assert_eq!(tab.sql, "SELECT 1;\nUPDATE users SET active = 0 WHERE ;");
        assert_eq!(tab.cursor_byte, tab.sql.len() - 1);
        assert!(!insert_where_in_statement_span(&mut tab, SqlDialect::MySql, 0, 8, 2.0));
    }

    #[test]
    fn builds_impact_count_sql_with_proper_quoting() {
        assert_eq!(
            build_impact_count_sql(SqlDialect::MySql, "user_data", Some("mms_dev")),
            "SELECT COUNT(*) FROM `mms_dev`.`user_data`"
        );
        assert_eq!(
            build_impact_count_sql(SqlDialect::PostgreSql, "public.users", Some("other")),
            "SELECT COUNT(*) FROM \"public\".\"users\""
        );
        assert_eq!(
            build_impact_count_sql(SqlDialect::Sqlite, "users", None),
            "SELECT COUNT(*) FROM \"users\""
        );
    }
}

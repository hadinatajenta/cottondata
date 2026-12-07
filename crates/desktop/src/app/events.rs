use super::er_diagram::ErRelation;
use super::query_tab::{result_set_label, BottomDeckTab, StoredResultSet};
use super::row_selection::RowSelection;
use super::server_form::ConnectionTestState;
use super::sql_fold::{fnv1a64 as fold_fnv1a64, QueryExecOutcome};
use super::update_modal::UpdateStatus;
use super::{CottonDataApp, ImpactCountStatus};
use crate::updater::ApplyOutcome;
use crate::worker::{SlotCmd, WorkerEvent};
use cottondata_core::ConnectionStatus;
use cottondata_driver::QueryOutcome;
use cottondata_grid::{ColumnarPage, StagedMutator};
use cottondata_sql::resolve_server_error_diagnostic;
use cottondata_storage::ConnectedServerState;
use eframe::egui;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

impl CottonDataApp {
    pub(super) fn process_worker_events(&mut self, ctx: &egui::Context) {
        let events = self.hub.poll_events();
        for ev in events {
            match ev {
                WorkerEvent::Connected { slot, runtime, catalog } => {
                    let current_schema = runtime.current_schema.clone();
                    let current_autocommit = runtime.autocommit;
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.status = ConnectionStatus::Connected;
                        s.runtime = Some(runtime);
                    }
                    self.catalogs[slot.index()] = Some(catalog);
                    self.slot_activity[slot.index()].reset();
                    if let Some(restore) = self.pending_restore[slot.index()].take() {
                        if let Some(saved_schema) = restore.active_schema {
                            if current_schema.as_deref() != Some(saved_schema.as_str()) {
                                self.hub.send(slot, SlotCmd::SetSchema(saved_schema));
                            }
                        }
                        if restore.autocommit != current_autocommit {
                            self.hub.send(slot, SlotCmd::SetAutocommit(restore.autocommit));
                        }
                    }
                    self.reload_bound_tables_for_slot(slot);
                    self.persist_sessions_now();
                    let label = self.slot_display_name(slot);
                    self.notify_success(format!("Connected to {label}"));
                }
                WorkerEvent::Disconnected { slot } => {
                    let label = self.slot_display_name(slot);
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.status = ConnectionStatus::Disconnected;
                        s.runtime = None;
                    }
                    self.catalogs[slot.index()] = None;
                    self.table_details.retain_slot_ne(slot.index());
                    self.table_details_loading.retain(|(s, _, _)| *s != slot.index());
                    self.processlists[slot.index()].clear();
                    self.health[slot.index()] = None;
                    self.clear_slot_activity(slot);
                    crate::purge_unused_memory();
                    self.persist_sessions_now();
                    self.notify_info(format!("Disconnected from {label}"));
                }
                WorkerEvent::ConnectionLost { slot } => {
                    let label = self.slot_display_name(slot);
                    let server_state = self.registry.get(slot).map(|s| {
                        (
                            s.profile.id.clone(),
                            s.runtime.as_ref().and_then(|r| r.current_schema.clone()),
                            s.runtime.as_ref().map(|r| r.autocommit).unwrap_or(true),
                        )
                    });
                    self.catalogs[slot.index()] = None;
                    self.table_details.retain_slot_ne(slot.index());
                    self.table_details_loading.retain(|(s, _, _)| *s != slot.index());
                    self.processlists[slot.index()].clear();
                    self.health[slot.index()] = None;
                    self.clear_slot_activity(slot);
                    crate::purge_unused_memory();
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.runtime = None;
                    }
                    if let Some((server_id, active_schema, autocommit)) = server_state {
                        if self.desired_connected_ids.contains(&server_id) {
                            self.pending_restore[slot.index()] = Some(ConnectedServerState {
                                server_id,
                                active_schema,
                                autocommit,
                            });
                            self.notify_warning(format!("Connection lost on {label} — reconnecting…"));
                            self.connect_slot_internal(slot, false);
                        } else if let Some(s) = self.registry.get_mut(slot) {
                            s.status = ConnectionStatus::Disconnected;
                            self.notify_warning(format!("Connection lost on {label}"));
                        }
                    }
                }
                WorkerEvent::Error { slot, tab_id, error } => {
                    let msg = error.to_string();
                    if tab_id.is_none() {
                        self.slot_activity[slot.index()].reset();
                        if let Some(s) = self.registry.get_mut(slot) {
                            if matches!(s.status, ConnectionStatus::Connecting) {
                                s.status = ConnectionStatus::Error(msg.clone());
                            }
                        }
                    }
                    let mut handled_inline_in_active_editor = false;
                    if let Some(tid) = tab_id {
                        let dialect = self.slot_dialect(Some(slot));
                        let active_db = self
                            .registry
                            .get(slot)
                            .and_then(|sl| sl.runtime.as_ref())
                            .and_then(|r| r.current_schema.as_deref());
                        let hints = self.catalogs[slot.index()]
                            .as_ref()
                            .map(|cat| cat.completion_hints(active_db))
                            .unwrap_or_default();
                        let active_tab_id = self.tabs.get(self.active_tab_idx).map(|t| t.id);
                        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tid) {
                            let was_loading_more = tab.is_loading_more;
                            tab.is_running = false;
                            tab.is_loading_more = false;
                            tab.is_activation_refresh = false;
                            tab.is_counting_rows = false;
                            tab.is_submitting_mutations = false;
                            tab.is_loading_full_cell = false;
                            if was_loading_more {
                                tab.scroll_fetch_failed = true;
                            } else {
                                let stmt_span = tab.last_executed_span.unwrap_or((0, tab.sql.len()));
                                if let Some(diag) = resolve_server_error_diagnostic(
                                    &tab.sql,
                                    stmt_span,
                                    &error.diagnostic,
                                    dialect,
                                    &hints,
                                ) {
                                    let spans = cottondata_sql::compute_line_spans(&tab.sql);
                                    let err_line = cottondata_sql::line_index_for_byte(&spans, diag.start_byte) + 1;
                                    tab.last_status_msg = format!("Query failed · Line {err_line}");
                                    tab.fold_state.unfold_enclosing_byte(&tab.sql, dialect, diag.start_byte);
                                    tab.server_diagnostic_sql_hash = fold_fnv1a64(tab.sql.as_bytes());
                                    tab.server_diagnostic = Some(diag);
                                    if tab.show_sql_editor && active_tab_id == Some(tid) {
                                        handled_inline_in_active_editor = true;
                                    }
                                } else {
                                    tab.last_status_msg = format!("Error: {}", error.diagnostic.summary);
                                }
                                tab.record_exec_outcome(
                                    QueryExecOutcome::Failed,
                                    error.diagnostic.summary.clone(),
                                );
                            }
                        }
                    }
                    self.after_save_action = None;
                    if handled_inline_in_active_editor {
                        self.clear_error_toast();
                    } else {
                        self.notify_error(msg);
                    }
                }
                WorkerEvent::CatalogUpdated { slot, catalog } => {
                    self.catalogs[slot.index()] = Some(catalog);
                    self.slot_activity[slot.index()].loading_schemas.clear();
                }
                WorkerEvent::TableDetailLoaded {
                    slot,
                    schema,
                    table,
                    detail,
                    show_in_inspector,
                } => {
                    for activity in &mut self.slot_activity {
                        if activity.is_loading_table_detail(&schema, &table) {
                            activity.loading_table_detail = None;
                        }
                    }
                    let key = (slot.index(), schema.to_ascii_lowercase(), table.to_ascii_lowercase());
                    self.table_details_loading.remove(&key);
                    self.table_details.insert(key, detail.clone());
                    if show_in_inspector {
                        self.ddl_view = Some((schema, table, detail));
                        self.bottom_tab = BottomDeckTab::DdlInspector;
                    }
                }
                WorkerEvent::QueryFinished {
                    slot,
                    tab_id,
                    outcome,
                    runtime,
                } => {
                    self.clear_error_toast();
                    let srv_name = self
                        .registry
                        .get(slot)
                        .map(|s| s.profile.name.clone())
                        .unwrap_or_else(|| slot.to_string());
                    let cur_schema = runtime.current_schema.clone();
                    let schema_changed = self
                        .registry
                        .get(slot)
                        .and_then(|s| s.runtime.as_ref())
                        .map(|r| r.current_schema != cur_schema)
                        .unwrap_or(false);
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.runtime = Some(runtime);
                    }
                    if schema_changed {
                        self.mark_session_dirty();
                    }
                    let mut preload_fk_target: Option<(String, String)> = None;
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_running = false;
                        tab.is_loading_more = false;
                        tab.scroll_fetch_failed = false;
                        let was_activation_refresh = tab.is_activation_refresh;
                        tab.is_activation_refresh = false;
                        tab.mutator.revert_all();
                        tab.inline_editor = None;
                        tab.selected_cell = None;
                        match outcome {
                            QueryOutcome::Rows(mut page) => {
                                page.shrink_to_fit();
                                if let Some((s, t)) = &tab.bound_table {
                                    preload_fk_target = Some((s.clone(), t.clone()));
                                    if tab.loaded_keyset_order.is_none() {
                                        if let Some((order_col, order_dir)) = &tab.filter_sort.order_by {
                                            let pk_cols: Vec<&str> = page
                                                .columns
                                                .iter()
                                                .filter(|c| c.is_primary_key)
                                                .map(|c| c.sql_column_name())
                                                .collect();
                                            if pk_cols.len() == 1 && pk_cols[0].eq_ignore_ascii_case(order_col) {
                                                tab.loaded_keyset_order = Some((order_col.clone(), *order_dir));
                                            }
                                        }
                                    }
                                } else {
                                    if tab.console_sort.is_none() {
                                        tab.console_base_sql = Some(page.executed_sql.clone());
                                    }
                                    tab.console_sorted_indices = None;
                                    if let Some(first) = page.columns.iter().find(|c| c.table.is_some()) {
                                        if let (Some(t), Some(s)) = (
                                            first.table.clone(),
                                            first.schema.clone().or_else(|| cur_schema.clone()),
                                        ) {
                                            preload_fk_target = Some((s, t));
                                        }
                                    }
                                }
                                let bytes = page.approx_bytes();
                                let more = if page.has_more_rows { "+" } else { "" };
                                tab.last_status_msg = format!(
                                    "{}{} rows · {} cols · {} ms · {:.1} KiB",
                                    page.row_count,
                                    more,
                                    page.columns.len(),
                                    page.elapsed_ms,
                                    bytes as f64 / 1024.0
                                );
                                if !was_activation_refresh {
                                    self.history = self.storage.record_history(
                                        srv_name,
                                        cur_schema,
                                        page.executed_sql.clone(),
                                        page.elapsed_ms,
                                        true,
                                    );
                                }
                                let evicted = self.memory_budget.record_allocation(format!("tab-{}", tab.id), bytes);
                                let status_msg = tab.last_status_msg.clone();
                                let batch_size = tab.loaded_batch_size;
                                let keyset_order = tab.loaded_keyset_order.clone();
                                let columns_unchanged = tab.page.as_ref().is_some_and(|previous_page| {
                                    previous_page.columns.len() == page.columns.len()
                                        && previous_page
                                            .columns
                                            .iter()
                                            .zip(page.columns.iter())
                                            .all(|(previous, current)| previous.name == current.name)
                                });
                                let page_col_count = page.columns.len();
                                if !columns_unchanged {
                                    tab.pinned_columns.clear();
                                } else {
                                    tab.pinned_columns.retain(|&c| c < page_col_count);
                                }
                                let preserved_pins = tab.pinned_columns.clone();
                                let page_arc = Arc::new(page);
                                if tab.result_sets.len() > 1 && tab.active_result_idx < tab.result_sets.len() {
                                    let idx = tab.active_result_idx;
                                    tab.result_sets[idx] = StoredResultSet {
                                        label: result_set_label(&page_arc, idx),
                                        page: Arc::clone(&page_arc),
                                        status_msg,
                                        mutator: StagedMutator::new(),
                                        column_widths: Vec::new(),
                                        pinned_columns: preserved_pins,
                                        selected_cell: None,
                                        row_selection: RowSelection::default(),
                                        batch_size,
                                        keyset_order,
                                        scroll_fetch_failed: false,
                                    };
                                } else {
                                    tab.result_sets = vec![StoredResultSet {
                                        label: result_set_label(&page_arc, 0),
                                        page: Arc::clone(&page_arc),
                                        status_msg,
                                        mutator: StagedMutator::new(),
                                        column_widths: Vec::new(),
                                        pinned_columns: preserved_pins,
                                        selected_cell: None,
                                        row_selection: RowSelection::default(),
                                        batch_size,
                                        keyset_order,
                                        scroll_fetch_failed: false,
                                    }];
                                    tab.active_result_idx = 0;
                                }
                                tab.page = Some(page_arc);
                                tab.last_loaded_at = Some(Instant::now());
                                tab.server_diagnostic = None;
                                tab.record_exec_outcome(
                                    QueryExecOutcome::Succeeded,
                                    tab.last_status_msg.clone(),
                                );
                                tab.bump_page_generation();
                                if tab.bound_table.is_none() || !columns_unchanged {
                                    tab.column_widths.clear();
                                }
                                tab.row_selection.clear();
                                tab.record_view = None;
                                tab.diff_rows = None;
                                self.evict_pages(&evicted);
                                if let Some((fk_schema, fk_table)) = preload_fk_target {
                                    self.ensure_table_detail_loaded(slot, &fk_schema, &fk_table);
                                }
                            }
                            QueryOutcome::Affected {
                                affected_rows,
                                last_insert_id,
                                warnings,
                                elapsed_ms,
                                executed_sql,
                            } => {
                                let lid = last_insert_id
                                    .filter(|&v| v > 0)
                                    .map(|v| format!(" · last_insert_id={v}"))
                                    .unwrap_or_default();
                                tab.last_status_msg = format!(
                                    "OK · {affected_rows} rows affected{lid} · {warnings} warnings · {elapsed_ms} ms"
                                );
                                tab.server_diagnostic = None;
                                tab.record_exec_outcome(
                                    QueryExecOutcome::Succeeded,
                                    tab.last_status_msg.clone(),
                                );
                                self.history =
                                    self.storage
                                        .record_history(srv_name, cur_schema, executed_sql, elapsed_ms, true);
                            }
                        }
                    }
                    self.bottom_tab = BottomDeckTab::DataGrid;
                }
                WorkerEvent::MoreRowsLoaded {
                    slot,
                    tab_id,
                    outcome,
                    runtime,
                } => {
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.runtime = Some(runtime);
                    }
                    let mut append_error: Option<String> = None;
                    let mut budget_update: Option<(String, usize)> = None;
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_loading_more = false;
                        if let QueryOutcome::Rows(next_page) = outcome {
                            if let Some(mut page_arc) = tab.page.take() {
                                let shared_with_rs = tab
                                    .result_sets
                                    .get(tab.active_result_idx)
                                    .is_some_and(|rs| Arc::ptr_eq(&rs.page, &page_arc));
                                if shared_with_rs {
                                    if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                        rs.page = Arc::new(ColumnarPage::new(Vec::new(), String::new()));
                                    }
                                }
                                let page = Arc::make_mut(&mut page_arc);
                                match page.append_page(&next_page) {
                                    Ok(added) => {
                                        if added == 0 {
                                            page.has_more_rows = false;
                                        }
                                        page.shrink_to_fit();
                                        let bytes = page.approx_bytes();
                                        let more = if page.has_more_rows { "+" } else { "" };
                                        let mode = if tab.loaded_keyset_order.is_some() {
                                            " · keyset"
                                        } else {
                                            ""
                                        };
                                        tab.last_status_msg = format!(
                                            "{}{} rows · {} cols · +{} in {} ms · {:.1} KiB{}",
                                            page.row_count,
                                            more,
                                            page.columns.len(),
                                            added,
                                            page.elapsed_ms,
                                            bytes as f64 / 1024.0,
                                            mode
                                        );
                                        if tab.console_sorted_indices.is_some() {
                                            if let Some((col_idx, _, dir)) = tab.console_sort {
                                                tab.console_sorted_indices =
                                                    Some(page.sorted_row_indices(col_idx, dir));
                                            }
                                        }
                                        let label = result_set_label(page, tab.active_result_idx);
                                        if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                            rs.label = label;
                                            rs.page = Arc::clone(&page_arc);
                                            rs.status_msg = tab.last_status_msg.clone();
                                            rs.scroll_fetch_failed = tab.scroll_fetch_failed;
                                        }
                                        tab.page = Some(page_arc);
                                        tab.bump_page_generation();
                                        budget_update = Some((format!("tab-{}", tab.id), bytes));
                                    }
                                    Err(err) => {
                                        tab.scroll_fetch_failed = true;
                                        page.has_more_rows = false;
                                        if shared_with_rs {
                                            if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                                rs.page = Arc::clone(&page_arc);
                                            }
                                        }
                                        tab.page = Some(page_arc);
                                        append_error = Some(err.to_string());
                                    }
                                }
                            }
                        } else {
                            tab.scroll_fetch_failed = true;
                            if let Some(mut page_arc) = tab.page.take() {
                                let shared_with_rs = tab
                                    .result_sets
                                    .get(tab.active_result_idx)
                                    .is_some_and(|rs| Arc::ptr_eq(&rs.page, &page_arc));
                                if shared_with_rs {
                                    if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                        rs.page = Arc::new(ColumnarPage::new(Vec::new(), String::new()));
                                    }
                                }
                                Arc::make_mut(&mut page_arc).has_more_rows = false;
                                if shared_with_rs {
                                    if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                        rs.page = Arc::clone(&page_arc);
                                    }
                                }
                                tab.page = Some(page_arc);
                            }
                        }
                    }
                    if let Some((key, bytes)) = budget_update {
                        let evicted = self.memory_budget.record_allocation(key, bytes);
                        self.evict_pages(&evicted);
                    }
                    if let Some(err) = append_error {
                        self.notify_warning(err);
                    }
                }
                WorkerEvent::ScriptFinished {
                    slot,
                    tab_id,
                    outcomes,
                    runtime,
                } => {
                    let srv_name = self
                        .registry
                        .get(slot)
                        .map(|s| s.profile.name.clone())
                        .unwrap_or_else(|| slot.to_string());
                    let cur_schema = runtime.current_schema.clone();
                    let schema_changed = self
                        .registry
                        .get(slot)
                        .and_then(|s| s.runtime.as_ref())
                        .map(|r| r.current_schema != cur_schema)
                        .unwrap_or(false);
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.runtime = Some(runtime);
                    }
                    if schema_changed {
                        self.mark_session_dirty();
                    }
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_running = false;
                        tab.mutator.revert_all();
                        tab.inline_editor = None;
                        tab.selected_cell = None;
                        let mut stored_sets = Vec::new();
                        let mut total_bytes = 0usize;
                        let mut affected_summary = Vec::new();
                        let mut total_ms = 0u64;
                        for outcome in outcomes {
                            match outcome {
                                QueryOutcome::Rows(mut page) => {
                                    page.shrink_to_fit();
                                    let bytes = page.approx_bytes();
                                    total_bytes += bytes;
                                    total_ms += page.elapsed_ms;
                                    let more = if page.has_more_rows { "+" } else { "" };
                                    let status_msg = format!(
                                        "{}{} rows · {} cols · {} ms · {:.1} KiB",
                                        page.row_count,
                                        more,
                                        page.columns.len(),
                                        page.elapsed_ms,
                                        bytes as f64 / 1024.0
                                    );
                                    self.history = self.storage.record_history(
                                        srv_name.clone(),
                                        cur_schema.clone(),
                                        page.executed_sql.clone(),
                                        page.elapsed_ms,
                                        true,
                                    );
                                    let idx = stored_sets.len();
                                    let label = result_set_label(&page, idx);
                                    stored_sets.push(StoredResultSet {
                                        label,
                                        page: Arc::new(page),
                                        status_msg,
                                        mutator: StagedMutator::new(),
                                        column_widths: Vec::new(),
                                        pinned_columns: Vec::new(),
                                        selected_cell: None,
                                        row_selection: RowSelection::default(),
                                        batch_size: tab.loaded_batch_size,
                                        keyset_order: None,
                                        scroll_fetch_failed: false,
                                    });
                                }
                                QueryOutcome::Affected {
                                    affected_rows,
                                    elapsed_ms,
                                    executed_sql,
                                    ..
                                } => {
                                    total_ms += elapsed_ms;
                                    affected_summary.push(format!("{affected_rows} rows affected"));
                                    self.history = self.storage.record_history(
                                        srv_name.clone(),
                                        cur_schema.clone(),
                                        executed_sql,
                                        elapsed_ms,
                                        true,
                                    );
                                }
                            }
                        }
                        if !stored_sets.is_empty() {
                            let count = stored_sets.len();
                            tab.set_result_sets(stored_sets);
                            tab.server_diagnostic = None;
                            tab.record_exec_outcome(
                                QueryExecOutcome::Succeeded,
                                format!("Script OK · {count} result set(s) · {total_ms} ms"),
                            );
                            let evicted = self
                                .memory_budget
                                .record_allocation(format!("tab-{}", tab.id), total_bytes);
                            self.evict_pages(&evicted);
                            self.clear_error_toast();
                            if count > 1 {
                                self.notify_success(format!(
                                    "Executed script: {count} result tabs ready ({total_ms} ms)"
                                ));
                            }
                        } else if !affected_summary.is_empty() {
                            tab.last_status_msg = format!(
                                "Script OK · {} ({total_ms} ms)",
                                affected_summary.join(" · ")
                            );
                            tab.server_diagnostic = None;
                            tab.record_exec_outcome(
                                QueryExecOutcome::Succeeded,
                                tab.last_status_msg.clone(),
                            );
                            self.clear_error_toast();
                        }
                    }
                    self.bottom_tab = BottomDeckTab::DataGrid;
                }
                WorkerEvent::RowCountLoaded { tab_id, total_rows } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_counting_rows = false;
                        if let Some(mut page_arc) = tab.page.take() {
                            let shared_with_rs = tab
                                .result_sets
                                .get(tab.active_result_idx)
                                .is_some_and(|rs| Arc::ptr_eq(&rs.page, &page_arc));
                            if shared_with_rs {
                                if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                    rs.page = Arc::new(ColumnarPage::new(Vec::new(), String::new()));
                                }
                            }
                            Arc::make_mut(&mut page_arc).total_rows_known = Some(total_rows);
                            if shared_with_rs {
                                if let Some(rs) = tab.result_sets.get_mut(tab.active_result_idx) {
                                    rs.page = Arc::clone(&page_arc);
                                }
                            }
                            tab.page = Some(page_arc);
                        }
                    }
                }
                WorkerEvent::ImpactedRowCountsLoaded { check_id, counts } => {
                    if let Some(guard) = self.unsafe_dml_guard_modal.as_mut() {
                        if guard.check_id == check_id {
                            for (stmt_idx, exact) in counts {
                                if let Some(flagged) = guard.flagged.iter_mut().find(|f| f.stmt_index == stmt_idx) {
                                    flagged.impact = match (exact, flagged.impact) {
                                        (Some(n), _) => ImpactCountStatus::Exact(n),
                                        (None, ImpactCountStatus::Checking { estimate: Some(est) }) => {
                                            ImpactCountStatus::Estimate(est)
                                        }
                                        (None, _) => ImpactCountStatus::Unavailable,
                                    };
                                }
                            }
                        }
                    }
                }
                WorkerEvent::MutationsSubmitted {
                    slot,
                    tab_id,
                    statement_count,
                    elapsed_ms,
                } => {
                    self.notify_success(format!("Saved {statement_count} SQL mutation(s) in {elapsed_ms} ms"));
                    let max_rows = self
                        .registry
                        .get(slot)
                        .map(|s| s.profile.page_size)
                        .unwrap_or(cottondata_core::DEFAULT_PAGE_SIZE);
                    let pending_after = self.after_save_action.take();
                    let mut reload_table_after_save = None;
                    let mut reload_sql_after_save = None;
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_submitting_mutations = false;
                        tab.mutator.revert_all();
                        tab.inline_editor = None;
                        if pending_after.is_none() {
                            if let Some((schema, table)) = tab.bound_table.clone() {
                                tab.is_running = true;
                                tab.is_loading_more = false;
                                tab.scroll_fetch_failed = false;
                                let filter_sort = tab.filter_sort.clone();
                                tab.last_requested_filter = filter_sort.clone();
                                tab.last_load_was_table_page = true;
                                reload_table_after_save = Some((schema, table, filter_sort));
                            } else if let Some(executed_sql) = tab
                                .page
                                .as_ref()
                                .map(|page| page.executed_sql.clone())
                                .filter(|sql| !sql.trim().is_empty())
                            {
                                tab.is_running = true;
                                tab.is_loading_more = false;
                                tab.scroll_fetch_failed = false;
                                let limit = tab.row_limit.unwrap_or(max_rows);
                                let effective_limit = if limit != cottondata_core::UNLIMITED_ROWS
                                    && cottondata_sql::has_explicit_row_limit(&executed_sql)
                                {
                                    cottondata_core::UNLIMITED_ROWS
                                } else {
                                    limit
                                };
                                reload_sql_after_save = Some((executed_sql, effective_limit));
                            }
                        }
                    }
                    if let Some((schema, table, filter_sort)) = reload_table_after_save {
                        let default_order_column = if filter_sort.order_by.is_none() {
                            self.single_pk_for_table(slot, &schema, &table)
                        } else {
                            None
                        };
                        self.hub.send(
                            slot,
                            SlotCmd::LoadTablePage {
                                tab_id,
                                schema,
                                table,
                                filter_sort,
                                default_order_column,
                                keyset_seek: None,
                            },
                        );
                    } else if let Some((sql, limit)) = reload_sql_after_save {
                        self.hub.send(
                            slot,
                            SlotCmd::ExecuteSql {
                                tab_id,
                                sql,
                                max_rows: limit,
                            },
                        );
                    }
                    if let Some(action) = pending_after {
                        self.execute_pending_discard_action(action);
                    }
                }
                WorkerEvent::FullCellLoaded {
                    tab_id,
                    row,
                    column,
                    value,
                } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_loading_full_cell = false;
                        if tab.selected_cell == Some((row, column)) {
                            match value {
                                Some(full_text) => {
                                    tab.cell_edit_is_null = false;
                                    tab.cell_edit_is_default = false;
                                    tab.cell_edit_buf = full_text;
                                    tab.is_inspector_open = true;
                                    tab.last_status_msg = "Loaded full cell value into inspector".into();
                                }
                                None => {
                                    tab.cell_edit_is_null = true;
                                    tab.cell_edit_is_default = false;
                                    tab.cell_edit_buf.clear();
                                    tab.is_inspector_open = true;
                                }
                            }
                        }
                    }
                }
                WorkerEvent::ExplainFinished { tab_id, result } => {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.is_running = false;
                        tab.explain = Some(result);
                    }
                    self.bottom_tab = BottomDeckTab::ExplainPlan;
                }
                WorkerEvent::RuntimeUpdated { slot, runtime } => {
                    self.slot_activity[slot.index()].is_session_command_pending = false;
                    if let Some(s) = self.registry.get_mut(slot) {
                        s.runtime = Some(runtime);
                    }
                    self.persist_sessions_now();
                }
                WorkerEvent::ProcesslistLoaded { slot, entries } => {
                    self.processlists[slot.index()] = entries;
                }
                WorkerEvent::HealthLoaded { slot, metrics } => {
                    self.health[slot.index()] = Some(metrics);
                    self.slot_activity[slot.index()].is_refreshing_monitor = false;
                }
                WorkerEvent::TestConnectionFinished {
                    request_id,
                    result,
                    elapsed_ms,
                } => {
                    if let Some(modal) = self.modal.as_mut() {
                        if modal.test_state == ConnectionTestState::Testing(request_id) {
                            modal.test_state = match result {
                                Ok(summary) => ConnectionTestState::Success { summary, elapsed_ms },
                                Err(err) => ConnectionTestState::Failed(err),
                            };
                        }
                    }
                }
                WorkerEvent::ExportProgress {
                    export_id,
                    rows_written,
                } => {
                    if let Some(exp) = self.active_export.as_mut() {
                        if exp.export_id == export_id {
                            exp.rows_written = rows_written;
                        }
                    }
                }
                WorkerEvent::ExportFinished {
                    export_id,
                    path,
                    result,
                    cancelled,
                } => {
                    if self.active_export.as_ref().is_some_and(|e| e.export_id == export_id) {
                        self.active_export = None;
                    }
                    match result {
                        Ok(rows) if cancelled => {
                            self.notify_warning(format!(
                                "Export cancelled after {rows} rows ({})",
                                path.display()
                            ));
                        }
                        Ok(rows) => {
                            self.notify_success(format!("Stream-exported {rows} rows to {}", path.display()));
                        }
                        Err(err) => {
                            self.notify_error(format!("Stream export failed: {err}"));
                        }
                    }
                }
                WorkerEvent::ImportProgress { rows_imported } => {
                    if let Some(modal) = self.import_modal.as_mut() {
                        modal.imported_rows = rows_imported;
                    }
                }
                WorkerEvent::ImportFinished {
                    slot,
                    schema,
                    table,
                    result,
                    cancelled,
                } => {
                    match result {
                        Ok(rows) if cancelled => {
                            if let Some(modal) = self.import_modal.as_mut() {
                                modal.is_running = false;
                                modal.cancel_flag = None;
                            }
                            self.notify_warning(format!(
                                "Import cancelled and rolled back ({rows} rows aborted)"
                            ));
                        }
                        Ok(rows) => {
                            self.import_modal = None;
                            self.notify_success(format!("Imported {rows} row(s) into {schema}.{table}"));
                            self.reload_bound_tables_for_slot(slot);
                        }
                        Err(err) => {
                            if let Some(modal) = self.import_modal.as_mut() {
                                modal.is_running = false;
                                modal.cancel_flag = None;
                                modal.error_msg = Some(err.clone());
                            }
                            self.notify_error(format!("Import failed (rolled back): {err}"));
                        }
                    }
                }
                WorkerEvent::SchemaCompared { result } => {
                    if let Some(modal) = self.schema_compare.as_mut() {
                        modal.is_comparing = false;
                        match result {
                            Ok(diff) => {
                                modal.diff = Some(diff);
                                modal.error_msg = None;
                            }
                            Err(err) => {
                                modal.error_msg = Some(err);
                            }
                        }
                    }
                }
                WorkerEvent::SchemaErLoaded {
                    slot,
                    schema,
                    relations,
                } => {
                    if let Some(er) = self.er_diagram.as_mut() {
                        if er.slot == slot && er.schema.eq_ignore_ascii_case(&schema) {
                            let mapped = relations
                                .into_iter()
                                .map(|(c, st, sc, tt, tc)| ErRelation {
                                    constraint_name: c,
                                    source_table: st,
                                    source_column: sc,
                                    target_table: tt,
                                    target_column: tc,
                                })
                                .collect();
                            er.apply_relations(mapped);
                        }
                    }
                }
                WorkerEvent::UpdateCheckFinished(result) => {
                    let was_silent = self.silent_update_check && !self.update_modal.open;
                    self.silent_update_check = false;
                    match result {
                        Ok(info) if info.is_newer => {
                            self.update_modal.status = UpdateStatus::Available(info);
                        }
                        Ok(_) => {
                            if was_silent {
                                self.update_modal.status = UpdateStatus::Idle;
                            } else {
                                self.update_modal.status = UpdateStatus::UpToDate {
                                    checked_at: "Just now".to_string(),
                                };
                            }
                        }
                        Err(err) => {
                            if was_silent {
                                self.update_modal.status = UpdateStatus::Idle;
                            } else {
                                self.update_modal.status = UpdateStatus::Failed(err);
                            }
                        }
                    }
                }
                WorkerEvent::UpdateProgress { downloaded, total } => {
                    if let UpdateStatus::Downloading {
                        downloaded: cur,
                        total: tot,
                        ..
                    } = &mut self.update_modal.status
                    {
                        *cur = downloaded;
                        *tot = total;
                    }
                }
                WorkerEvent::UpdateReady { info, file_path } => {
                    self.update_modal.status = UpdateStatus::Applying(info.clone());
                    match crate::updater::apply_update_and_relaunch(&file_path, &info) {
                        Ok(ApplyOutcome::Relaunching) => {
                            self.persist_sessions_now();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Ok(ApplyOutcome::DownloadedPackage {
                            path,
                            install_command,
                        }) => {
                            self.update_modal.status = UpdateStatus::DownloadedPackage {
                                path,
                                install_command,
                            };
                        }
                        Err(err) => {
                            self.update_modal.status = UpdateStatus::Failed(err);
                        }
                    }
                }
                WorkerEvent::UpdateFailed(err) => {
                    if self.update_modal.cancel_flag.load(Ordering::Relaxed) {
                        let prev_info = match &self.update_modal.status {
                            UpdateStatus::Downloading { info, .. } => Some(info.clone()),
                            _ => None,
                        };
                        self.update_modal.status = match prev_info {
                            Some(info) => UpdateStatus::Available(info),
                            None => UpdateStatus::Idle,
                        };
                    } else {
                        self.update_modal.status = UpdateStatus::Failed(err);
                    }
                }
            }
        }
    }

    fn clear_slot_activity(&mut self, slot: cottondata_core::ServerSlotId) {
        self.slot_activity[slot.index()].reset();
        for tab in self.tabs.iter_mut().filter(|tab| tab.slot == Some(slot)) {
            tab.is_running = false;
            tab.is_counting_rows = false;
            tab.is_submitting_mutations = false;
            tab.is_activation_refresh = false;
        }
    }

    fn evict_pages(&mut self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        let mut evicted_any = false;
        for key in keys {
            if let Some(id_str) = key.strip_prefix("tab-") {
                if let Ok(tid) = id_str.parse::<u64>() {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tid) {
                        tab.page = None;
                        tab.result_sets.clear();
                        tab.active_result_idx = 0;
                        tab.reset_console_sort();
                        tab.bump_page_generation();
                        tab.last_status_msg =
                            "Page evicted by the 16 MiB RAM budget. Run or reload to fetch it again".into();
                        evicted_any = true;
                    }
                }
            }
        }
        if evicted_any {
            crate::purge_unused_memory();
        }
    }
}

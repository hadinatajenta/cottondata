use super::server_form::{ConnectionTestState, ServerFormTab, ServerModalState, ENV_COLOR_SWATCHES};
use super::{CottonDataApp, ImpactCountStatus};
use crate::theme::{highlight_mysql_editor_layout, Palette};
use crate::ui_kit::{
    banner, busy_indicator, caption, danger_button, env_pill_button, field_label, icon, inset_frame,
    modal_shell, option_card, password_input, pill, primary_button, secondary_button,
    section_heading, segmented_tabs, styled_text_input, toggle_card, ModalConfig,
};
use crate::worker::SlotCmd;
use cottondata_core::{DatabaseEngine, EnvironmentTag, TlsMode, MAX_ENVIRONMENT_LABEL_CHARS};
use cottondata_sql::UnsafeDmlKind;
use eframe::egui::{self, Color32, RichText};

impl CottonDataApp {
    pub(super) fn render_modals(&mut self, ctx: &egui::Context, p: Palette) {
        self.render_sessions_modal(ctx, p);
        self.render_snippet_modal(ctx, p);
        self.render_param_modal(ctx, p);
        self.render_structure_editor_modal(ctx, p);
        self.render_import_modal(ctx, p);
        self.render_schema_compare_modal(ctx, p);
        self.render_er_diagram_modal(ctx, p);
        self.render_row_diff_modal(ctx, p);
        self.render_unsaved_guard_modal(ctx, p);
        self.render_unsafe_dml_guard_modal(ctx, p);
        self.render_sql_preview_modal(ctx, p);
        self.render_server_modal(ctx, p);
    }

    fn render_unsaved_guard_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(pending_action) = self.unsaved_guard_modal.clone() else {
            return;
        };
        let (deletes, updates, inserts) = self.tabs[self.active_tab_idx].mutator.pending_summary();
        let mut decision: Option<u8> = None;

        let outcome = modal_shell(
            ctx,
            p,
            ModalConfig {
                id: "unsaved_changes_modal",
                icon_glyph: icon::WARNING,
                icon_color: p.warning,
                title: "Unsaved Cell Changes",
                subtitle: Some("Commit or discard staged edits before continuing"),
                accent_bar: Some(p.warning),
                width: 440.0,
                max_height: None,
                dismiss_on_backdrop: true,
            },
            |ui| {
                ui.horizontal(|ui| {
                    if deletes > 0 {
                        pill(ui, &format!("DELETE {deletes}"), p.danger);
                    }
                    if updates > 0 {
                        pill(ui, &format!("UPDATE {updates}"), p.warning);
                    }
                    if inserts > 0 {
                        pill(ui, &format!("INSERT {inserts}"), p.success);
                    }
                });
                ui.add_space(10.0);
                ui.label(
                    RichText::new("This tab has uncommitted edits staged in memory.")
                        .size(13.0)
                        .color(p.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Save your changes to the database first, or discard them to continue.")
                        .size(12.0)
                        .color(p.text_muted),
                );
            },
            |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, p, icon::FLOPPY_DISK, "Save & continue", true).clicked() {
                        decision = Some(1);
                    }
                    if secondary_button(ui, p, icon::TRASH, "Discard", true).clicked() {
                        decision = Some(2);
                    }
                    if secondary_button(ui, p, icon::X, "Cancel", true).clicked() {
                        decision = Some(0);
                    }
                });
            },
        );

        if outcome.closed && decision.is_none() {
            decision = Some(0);
        }

        match decision {
            Some(1) => {
                self.unsaved_guard_modal = None;
                self.after_save_action = Some(pending_action);
                self.trigger_save_active_tab(false);
            }
            Some(2) => {
                self.unsaved_guard_modal = None;
                self.execute_pending_discard_action(pending_action);
            }
            Some(0) => {
                self.unsaved_guard_modal = None;
            }
            _ => {}
        }
    }

    fn render_unsafe_dml_guard_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(state) = self.unsafe_dml_guard_modal.take() else {
            return;
        };
        let server_info = self.registry.get(state.slot).map(|s| {
            let display_num = self
                .registry
                .display_number_of(state.slot)
                .unwrap_or_else(|| state.slot.display_number());
            (
                format!("#{display_num} {}", s.profile.name),
                s.profile.env_display_label().to_string(),
                s.profile.is_production(),
            )
        });
        let is_prod = server_info.as_ref().is_some_and(|(_, _, prod)| *prod);

        let has_update = state
            .flagged
            .iter()
            .any(|f| f.kind == UnsafeDmlKind::UpdateWithoutWhere);
        let has_delete = state
            .flagged
            .iter()
            .any(|f| f.kind == UnsafeDmlKind::DeleteWithoutWhere);
        let title = match (has_update, has_delete) {
            (true, true) => "Proceed with UPDATE / DELETE Without WHERE?",
            (true, false) => "Proceed with UPDATE Without WHERE?",
            (false, true) => "Proceed with DELETE Without WHERE?",
            (false, false) => "Proceed with Unsafe Query?",
        };
        let subtitle = match &server_info {
            Some((name, env_label, _)) => {
                format!("{} unsafe statement(s) · {name} [{env_label}]", state.flagged.len())
            }
            None => format!("{} unsafe statement(s)", state.flagged.len()),
        };

        let preview_sql = if state.statements.len() == 1 {
            state.flagged[0].sql.clone()
        } else {
            state
                .flagged
                .iter()
                .map(|f| format!("-- Statement #{}\n{};", f.stmt_index, f.sql))
                .collect::<Vec<_>>()
                .join("\n\n")
        };

        let is_checking_any = state
            .flagged
            .iter()
            .any(|f| matches!(f.impact, ImpactCountStatus::Checking { .. }));

        let impact_banner_msg = if state.flagged.len() == 1 {
            let item = &state.flagged[0];
            let verb = match item.kind {
                UnsafeDmlKind::UpdateWithoutWhere => "UPDATE",
                UnsafeDmlKind::DeleteWithoutWhere => "DELETE",
            };
            let table_label = item
                .table
                .as_deref()
                .map(|t| format!("`{t}`"))
                .unwrap_or_else(|| "the target table".into());
            let prod_prefix = if is_prod { "PRODUCTION SERVER · " } else { "" };
            match item.impact {
                ImpactCountStatus::Exact(n) => format!(
                    "{prod_prefix}This {verb} has no WHERE condition and will impact {} row(s) in {table_label}.",
                    format_u64_commas(n)
                ),
                ImpactCountStatus::Estimate(n) => format!(
                    "{prod_prefix}This {verb} has no WHERE condition and will impact ~{} row(s) in {table_label}.",
                    format_u64_commas(n)
                ),
                ImpactCountStatus::Checking { estimate: Some(n) } => format!(
                    "{prod_prefix}Checking exact row count… (~{} row(s) estimated to be impacted in {table_label}).",
                    format_u64_commas(n)
                ),
                ImpactCountStatus::Checking { estimate: None } => format!(
                    "{prod_prefix}Counting rows in {table_label} that will be impacted by this {verb}…"
                ),
                ImpactCountStatus::Unavailable => format!(
                    "{prod_prefix}This {verb} has no WHERE condition and will impact EVERY row in {table_label}."
                ),
            }
        } else {
            let mut exact_sum: u64 = 0;
            let mut all_exact = true;
            for item in &state.flagged {
                match item.impact {
                    ImpactCountStatus::Exact(n) => exact_sum = exact_sum.saturating_add(n),
                    _ => {
                        all_exact = false;
                        break;
                    }
                }
            }
            let prod_prefix = if is_prod { "PRODUCTION SERVER · " } else { "" };
            if all_exact {
                format!(
                    "{prod_prefix}{} statements have no WHERE condition and will impact {} total row(s).",
                    state.flagged.len(),
                    format_u64_commas(exact_sum)
                )
            } else {
                format!(
                    "{prod_prefix}{} statements have no WHERE condition and will impact every row in their target tables.",
                    state.flagged.len()
                )
            }
        };

        let mut proceed_now = false;
        let mut cancel_now = false;
        let mut edit_in_editor = false;

        let outcome = modal_shell(
            ctx,
            p,
            ModalConfig {
                id: "unsafe_dml_guard_modal",
                icon_glyph: icon::WARNING,
                icon_color: p.danger,
                title,
                subtitle: Some(&subtitle),
                accent_bar: Some(p.danger),
                width: 600.0,
                max_height: None,
                dismiss_on_backdrop: false,
            },
            |ui| {
                banner(ui, p, p.danger, icon::WARNING, &impact_banner_msg, false);
                if is_checking_any {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        busy_indicator(ui, p, "Checking impacted row count…");
                    });
                }
                ui.add_space(8.0);

                ui.horizontal_wrapped(|ui| {
                    for flagged in &state.flagged {
                        let (verb, tone) = match flagged.kind {
                            UnsafeDmlKind::UpdateWithoutWhere => ("UPDATE", p.warning),
                            UnsafeDmlKind::DeleteWithoutWhere => ("DELETE", p.danger),
                        };
                        let impact_suffix = match flagged.impact {
                            ImpactCountStatus::Exact(n) => format!(" · {} rows", format_u64_commas(n)),
                            ImpactCountStatus::Estimate(n) => format!(" · ~{} rows", format_u64_commas(n)),
                            ImpactCountStatus::Checking { estimate: Some(n) } => {
                                format!(" · ~{} rows…", format_u64_commas(n))
                            }
                            ImpactCountStatus::Checking { estimate: None } => " · counting…".into(),
                            ImpactCountStatus::Unavailable => " · all rows".into(),
                        };
                        let label = match &flagged.table {
                            Some(t) => format!("{verb} {t}{impact_suffix}"),
                            None => format!("{verb}{impact_suffix}"),
                        };
                        pill(ui, &label, tone);
                    }
                });
                ui.add_space(8.0);

                let palette_copy = p;
                let mut layouter = move |ui: &egui::Ui, string: &str, _wrap_width: f32| {
                    highlight_mysql_editor_layout(ui, string, palette_copy)
                };
                let mut preview_buf = preview_sql.clone();
                inset_frame(p).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("unsafe_dml_preview_scroll")
                        .max_height(210.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut preview_buf)
                                    .code_editor()
                                    .frame(false)
                                    .layouter(&mut layouter)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(7),
                            );
                        });
                });
            },
            |ui| {
                if secondary_button(ui, p, icon::PENCIL_SIMPLE, "Add WHERE in Editor", true)
                    .on_hover_text("Cancel execution and insert a WHERE clause in the SQL editor")
                    .clicked()
                {
                    edit_in_editor = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if danger_button(ui, p, icon::PLAY, "Proceed", true)
                        .on_hover_text("Proceed and execute this query without a WHERE condition")
                        .clicked()
                    {
                        proceed_now = true;
                    }
                    if secondary_button(ui, p, icon::X, "Cancel", true).clicked() {
                        cancel_now = true;
                    }
                });
            },
        );

        if proceed_now {
            self.dispatch_statements_confirmed(state.slot, state.tab_id, state.statements, state.max_rows);
        } else if edit_in_editor {
            let stmt_idx = state.flagged.first().map(|f| f.stmt_index.saturating_sub(1));
            let span = self
                .tabs
                .iter()
                .find(|t| t.id == state.tab_id)
                .and_then(|t| stmt_idx.and_then(|i| t.last_executed_stmt_spans.get(i).copied()));
            let now_secs = ctx.input(|i| i.time);
            self.focus_and_insert_where_in_tab(ctx, state.tab_id, span, now_secs);
        } else if !cancel_now && !outcome.closed {
            self.unsafe_dml_guard_modal = Some(state);
        }
    }

    fn render_sql_preview_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some((tab_id, script, statements)) = self.sql_preview_modal.clone() else {
            return;
        };
        let active_slot = self.tabs[self.active_tab_idx].slot.or(self.active_slot);
        let server_info = active_slot.and_then(|slot| {
            let s = self.registry.get(slot)?;
            let display_num = self
                .registry
                .display_number_of(slot)
                .unwrap_or_else(|| slot.display_number());
            Some((
                format!("#{display_num} {}", s.profile.name),
                s.profile.env_display_label().to_string(),
                s.profile.env_display_rgb(),
                s.profile.is_production(),
            ))
        });
        let is_prod = server_info.as_ref().is_some_and(|(_, _, _, prod)| *prod);
        let modal_accent = if is_prod {
            p.danger
        } else if let Some((_, _, [r, g, b], _)) = &server_info {
            Color32::from_rgb(*r, *g, *b)
        } else {
            p.accent
        };
        let subtitle = match &server_info {
            Some((name, env_label, _, _)) => format!("{} statement(s) · {name} [{env_label}]", statements.len()),
            None => format!("{} statement(s)", statements.len()),
        };

        let mut submit_now = false;
        let mut cancel_now = false;

        let outcome = modal_shell(
            ctx,
            p,
            ModalConfig {
                id: "sql_preview_modal",
                icon_glyph: icon::CODE,
                icon_color: modal_accent,
                title: "Preview Staged Transaction",
                subtitle: Some(&subtitle),
                accent_bar: Some(modal_accent),
                width: 660.0,
                max_height: None,
                dismiss_on_backdrop: false,
            },
            |ui| {
                if is_prod {
                    banner(
                        ui,
                        p,
                        p.danger,
                        icon::WARNING,
                        "Production server target — verify every statement carefully before committing.",
                        false,
                    );
                    ui.add_space(10.0);
                }
                caption(
                    ui,
                    p,
                    "All changes run atomically in order: DELETE → UPDATE → INSERT (rolled back on any error).",
                );
                ui.add_space(8.0);
                let palette_copy = p;
                let mut layouter = move |ui: &egui::Ui, string: &str, _wrap_width: f32| {
                    highlight_mysql_editor_layout(ui, string, palette_copy)
                };
                let mut preview_buf = script.clone();
                inset_frame(p).show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("sql_preview_scroll")
                        .max_height(300.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut preview_buf)
                                    .code_editor()
                                    .frame(false)
                                    .layouter(&mut layouter)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(12),
                            );
                        });
                });
            },
            |ui| {
                if secondary_button(ui, p, icon::COPY, "Copy SQL", true).clicked() {
                    ui.ctx().copy_text(script.clone());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, p, icon::CHECK_CIRCLE, "Commit transaction", true).clicked() {
                        submit_now = true;
                    }
                    if secondary_button(ui, p, icon::X, "Cancel", true).clicked() {
                        cancel_now = true;
                    }
                });
            },
        );

        if submit_now {
            if let Some(slot) = active_slot {
                if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                    tab.is_submitting_mutations = true;
                }
                self.hub.send(slot, SlotCmd::SubmitMutations { tab_id, statements });
            }
            self.sql_preview_modal = None;
        } else if cancel_now || outcome.closed {
            self.sql_preview_modal = None;
            self.after_save_action = None;
        }
    }

    fn render_server_modal(&mut self, ctx: &egui::Context, p: Palette) {
        let Some(mut state) = self.modal.take() else {
            return;
        };
        let mut keep_open = true;
        let mut save_clicked = false;
        let mut test_clicked = false;

        let [er, eg, eb] = state.preview_rgb();
        let env_color = Color32::from_rgb(er, eg, eb);
        let title = if let Some(slot) = state.editing_slot {
            let display_num = self
                .registry
                .display_number_of(slot)
                .unwrap_or_else(|| slot.display_number());
            format!("Edit Connection (#{display_num})")
        } else {
            format!(
                "New Connection (Slot {}/{})",
                self.registry.count() + 1,
                self.registry.max_servers()
            )
        };
        let subtitle = if state.engine.is_file_based() {
            format!("{} · {}", state.engine.label(), state.database_file)
        } else if state.use_unix_socket && state.engine.supports_unix_socket() {
            format!("{} · {}", state.engine.label(), state.socket_path)
        } else {
            format!("{} · {}:{}", state.engine.label(), state.host, state.port)
        };

        let cmd_enter = ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
        if cmd_enter {
            save_clicked = true;
        }
        let test_state_snapshot = state.test_state.clone();

        let outcome = modal_shell(
            ctx,
            p,
            ModalConfig {
                id: "server_connection_modal",
                icon_glyph: icon::DATABASE,
                icon_color: env_color,
                title: &title,
                subtitle: Some(&subtitle),
                accent_bar: Some(env_color),
                width: 600.0,
                max_height: Some(540.0),
                dismiss_on_backdrop: false,
            },
            |ui| {
                if let Some(err) = &state.error_msg {
                    banner(ui, p, p.danger, icon::WARNING, err, false);
                    ui.add_space(10.0);
                }

                ui.horizontal(|ui| {
                    segmented_tabs(
                        ui,
                        p,
                        &mut state.active_tab,
                        &[
                            (ServerFormTab::General, icon::PLUG, "General"),
                            (ServerFormTab::Security, icon::SHIELD_CHECK, "Security & TLS"),
                            (ServerFormTab::Ssh, icon::LOCK_KEY, "SSH Tunnel"),
                        ],
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let uri_label = if state.show_uri_bar { "Hide URL" } else { "Paste URL" };
                        if secondary_button(ui, p, icon::LINK, uri_label, true)
                            .on_hover_text("Parse mysql:// or sqlserver:// connection URL")
                            .clicked()
                        {
                            state.show_uri_bar = !state.show_uri_bar;
                        }
                    });
                });

                if state.show_uri_bar {
                    ui.add_space(10.0);
                    inset_frame(p).show(ui, |ui| {
                        field_label(ui, p, "Connection URL (mysql:// or sqlserver://)");
                        let avail = ui.available_width();
                        ui.horizontal(|ui| {
                            let input_w = (avail - 86.0).max(160.0);
                            let resp = styled_text_input(
                                ui,
                                p,
                                "server_uri_input",
                                &mut state.uri_input,
                                "mysql://user:pass@127.0.0.1:3306/mydb?ssl-mode=required",
                                input_w,
                            );
                            let submit_uri =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if submit_uri || primary_button(ui, p, icon::CHECK, "Apply", true).clicked() {
                                let raw = state.uri_input.clone();
                                match state.apply_connection_uri(&raw) {
                                    Ok(()) => {
                                        state.show_uri_bar = false;
                                        state.uri_input.clear();
                                    }
                                    Err(err) => {
                                        state.error_msg = Some(err);
                                    }
                                }
                            }
                        });
                    });
                }

                ui.add_space(14.0);

                match state.active_tab {
                    ServerFormTab::General => render_general_tab(ui, p, &mut state),
                    ServerFormTab::Security => render_security_tab(ui, p, &mut state),
                    ServerFormTab::Ssh => render_ssh_tab(ui, p, &mut state),
                }
            },
            |ui| {
                let is_testing = matches!(test_state_snapshot, ConnectionTestState::Testing(_));
                if secondary_button(ui, p, icon::LIGHTNING, "Test Connection", !is_testing)
                    .on_hover_text("Verify connectivity, credentials, and TLS before saving")
                    .clicked()
                {
                    test_clicked = true;
                }

                match &test_state_snapshot {
                    ConnectionTestState::Idle => {}
                    ConnectionTestState::Testing(_) => {
                        ui.add_space(6.0);
                        busy_indicator(ui, p, "Testing…");
                    }
                    ConnectionTestState::Success { summary, elapsed_ms } => {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{} {summary} · {elapsed_ms} ms", icon::CHECK_CIRCLE))
                                    .size(11.5)
                                    .color(p.success),
                            )
                            .truncate(),
                        );
                    }
                    ConnectionTestState::Failed(err) => {
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{} Test failed", icon::WARNING))
                                    .size(11.5)
                                    .color(p.danger),
                            )
                            .truncate(),
                        )
                        .on_hover_text(err);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if primary_button(ui, p, icon::FLOPPY_DISK, "Save Server", true)
                        .on_hover_text("Save server profile (Cmd/Ctrl+Enter)")
                        .clicked()
                    {
                        save_clicked = true;
                    }
                    if secondary_button(ui, p, icon::X, "Cancel", true).clicked() {
                        keep_open = false;
                    }
                });
            },
        );

        if outcome.closed {
            keep_open = false;
        }

        if test_clicked {
            let existing_id = state
                .editing_slot
                .and_then(|s| self.registry.get(s))
                .map(|sl| sl.profile.id.clone());
            match state.build_profile(existing_id) {
                Ok(profile) => {
                    self.test_conn_seq += 1;
                    let req_id = self.test_conn_seq;
                    state.error_msg = None;
                    state.test_state = ConnectionTestState::Testing(req_id);
                    let pw = (!state.password.is_empty()).then(|| state.password.clone());
                    self.hub.test_connection_async(req_id, profile, pw);
                }
                Err(err) => {
                    state.error_msg = Some(err);
                }
            }
        }

        if save_clicked {
            let existing_id = state
                .editing_slot
                .and_then(|s| self.registry.get(s))
                .map(|sl| sl.profile.id.clone());
            match state.build_profile(existing_id) {
                Ok(profile) => {
                    let profile_id = profile.id.clone();
                    let saved_name = profile.name.clone();
                    let res = if let Some(slot_id) = state.editing_slot {
                        self.registry.update(slot_id, profile).map(|_| slot_id)
                    } else {
                        self.registry.add(profile)
                    };
                    match res {
                        Ok(slot_id) => {
                            if !state.password.is_empty() {
                                self.storage
                                    .save_password(&profile_id, &state.password, state.save_in_keychain);
                            }
                            if let Err(err) = self.storage.save_registry(&self.registry) {
                                self.notify_error(format!("Could not save server list: {err}"));
                            } else {
                                let display_num = self
                                    .registry
                                    .display_number_of(slot_id)
                                    .unwrap_or_else(|| slot_id.display_number());
                                self.notify_success(format!("Saved server #{display_num} {saved_name}"));
                            }
                            self.active_slot = Some(slot_id);
                            keep_open = false;
                        }
                        Err(err) => {
                            state.error_msg = Some(err.to_string());
                        }
                    }
                }
                Err(err) => {
                    state.error_msg = Some(err);
                }
            }
        }

        if keep_open {
            self.modal = Some(state);
        }
    }
}

fn render_general_tab(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState) {
    let full_w = ui.available_width();
    let gap = 12.0;

    section_heading(ui, p, "Database Engine");
    ui.add_space(6.0);
    let cards_per_row = 3usize;
    let card_w = (full_w - gap * (cards_per_row as f32 - 1.0)) / cards_per_row as f32;
    for engine_row in DatabaseEngine::ALL.chunks(cards_per_row) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &engine in engine_row {
                let (glyph, subtitle) = engine_card_details(engine);
                if option_card(ui, p, glyph, engine.label(), subtitle, state.engine == engine, card_w).clicked() {
                    state.switch_engine(engine);
                    state.test_state = ConnectionTestState::Idle;
                }
            }
        });
        ui.add_space(6.0);
    }

    ui.add_space(14.0);
    let name_w = (full_w - gap) * 0.44;
    let env_w = full_w - gap - name_w;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(name_w);
            field_label(ui, p, "Connection Name");
            styled_text_input(ui, p, "srv_name", &mut state.name, "e.g. Prod Main DB", name_w);
        });
        ui.vertical(|ui| {
            ui.set_width(env_w);
            field_label(ui, p, "Environment");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
                for env in [
                    EnvironmentTag::Production,
                    EnvironmentTag::Staging,
                    EnvironmentTag::Development,
                    EnvironmentTag::Local,
                ] {
                    let [r, g, b] = env.rgb();
                    let selected = !state.custom_env_mode && state.environment == env;
                    if env_pill_button(ui, p, env.label(), Color32::from_rgb(r, g, b), selected).clicked() {
                        state.custom_env_mode = false;
                        state.environment = env;
                        state.production_guard = matches!(env, EnvironmentTag::Production);
                    }
                }
                let [cr, cg, cb] = state.environment_color;
                if env_pill_button(
                    ui,
                    p,
                    "CUSTOM",
                    Color32::from_rgb(cr, cg, cb),
                    state.custom_env_mode,
                )
                .clicked()
                {
                    state.custom_env_mode = true;
                }
            });
        });
    });

    if state.custom_env_mode {
        ui.add_space(10.0);
        render_custom_environment_editor(ui, p, state);
    }

    ui.add_space(12.0);
    if state.engine.is_file_based() {
        render_database_file_field(ui, p, state, full_w);
        return;
    }
    if state.engine.supports_unix_socket() {
        ui.horizontal(|ui| {
            field_label(ui, p, "Transport");
            ui.add_space(8.0);
            segmented_tabs(
                ui,
                p,
                &mut state.use_unix_socket,
                &[(false, icon::GLOBE, "TCP/IP"), (true, icon::PLUG, "Unix Socket")],
            );
        });
        ui.add_space(10.0);
    }

    if state.use_unix_socket && state.engine.supports_unix_socket() {
        field_label(ui, p, "Unix Socket Path");
        let socket_hint = if state.engine == DatabaseEngine::PostgreSql {
            "/tmp/.s.PGSQL.5432 or /var/run/postgresql"
        } else {
            "/tmp/mysql.sock"
        };
        styled_text_input(ui, p, "srv_socket", &mut state.socket_path, socket_hint, full_w);
    } else {
        let port_w = 110.0;
        let host_w = (full_w - gap - port_w).max(140.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.vertical(|ui| {
                ui.set_width(host_w);
                field_label(ui, p, "Host");
                styled_text_input(ui, p, "srv_host", &mut state.host, "127.0.0.1 or db.internal", host_w);
            });
            ui.vertical(|ui| {
                ui.set_width(port_w);
                field_label(ui, p, "Port");
                let default_port = state.engine.default_port().to_string();
                styled_text_input(ui, p, "srv_port", &mut state.port, &default_port, port_w);
            });
        });
    }

    ui.add_space(12.0);
    let half_w = (full_w - gap) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(half_w);
            field_label(ui, p, "Username");
            let default_user = state.engine.default_username();
            styled_text_input(ui, p, "srv_user", &mut state.username, default_user, half_w);
        });
        ui.vertical(|ui| {
            ui.set_width(half_w);
            field_label(ui, p, "Password");
            password_input(
                ui,
                p,
                "srv_pass",
                &mut state.password,
                &mut state.show_password,
                "Optional password",
                half_w,
            );
        });
    });

    ui.add_space(12.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(half_w);
            field_label(ui, p, state.engine.database_label());
            let database_hint = match state.engine {
                DatabaseEngine::PostgreSql => "postgres (default)",
                DatabaseEngine::CockroachDb => "defaultdb (default)",
                _ => "Optional",
            };
            styled_text_input(ui, p, "srv_schema", &mut state.default_schema, database_hint, half_w);
        });
        ui.vertical(|ui| {
            ui.set_width(half_w);
            field_label(ui, p, "Credential Vault");
            ui.add_space(4.0);
            let vault_label = if cfg!(target_os = "macos") {
                "Store password in macOS Keychain"
            } else {
                "Keep password in memory for session"
            };
            ui.checkbox(&mut state.save_in_keychain, vault_label);
        });
    });
}

fn render_custom_environment_editor(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState) {
    let [cr, cg, cb] = state.environment_color;
    let active_color = Color32::from_rgb(cr, cg, cb);

    inset_frame(p).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        let inner_w = ui.available_width();
        let char_count = state.environment_label.trim().chars().count();
        let over_limit = char_count > MAX_ENVIRONMENT_LABEL_CHARS;

        ui.horizontal(|ui| {
            field_label(ui, p, "Custom Environment Label");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count_color = if over_limit { p.danger } else { p.text_muted };
                ui.label(
                    RichText::new(format!("{char_count}/{MAX_ENVIRONMENT_LABEL_CHARS}"))
                        .size(11.0)
                        .color(count_color),
                );
            });
        });

        ui.horizontal(|ui| {
            let input_w = (inner_w - 130.0).max(180.0);
            styled_text_input(
                ui,
                p,
                "srv_custom_env_label",
                &mut state.environment_label,
                "QA, UAT, DR, Sandbox, Client A",
                input_w,
            );
            ui.add_space(6.0);
            pill(ui, state.preview_label(), active_color);
        });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Badge Color").size(11.5).strong().color(p.text_muted));
            ui.add_space(8.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            for &(swatch_name, rgb) in ENV_COLOR_SWATCHES {
                let swatch_color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                let is_selected = state.environment_color == rgb;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                let resp = resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(swatch_name);
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter();
                    let center = rect.center();
                    if is_selected {
                        painter.circle_stroke(center, 10.0, egui::Stroke::new(2.0, p.text_primary));
                        painter.circle_filled(center, 7.5, swatch_color);
                        painter.text(
                            center,
                            egui::Align2::CENTER_CENTER,
                            icon::CHECK,
                            egui::FontId::proportional(10.0),
                            Color32::WHITE,
                        );
                    } else {
                        let radius = if resp.hovered() { 9.0 } else { 8.0 };
                        painter.circle_filled(center, radius, swatch_color);
                    }
                }
                if resp.clicked() {
                    state.environment_color = rgb;
                }
            }
        });

        ui.add_space(8.0);
        ui.checkbox(
            &mut state.production_guard,
            "Production safety guard (confirm before writes)",
        )
        .on_hover_text("Require SQL preview confirmation before committing edits or schema changes");
    });
}

fn engine_card_details(engine: DatabaseEngine) -> (&'static str, &'static str) {
    match engine {
        DatabaseEngine::MySql => (icon::DATABASE, "MySQL 5.7+ / 8.x / MariaDB · 3306"),
        DatabaseEngine::PostgreSql => (icon::DATABASE, "PostgreSQL 9.6+ · Supabase · Neon · 5432"),
        DatabaseEngine::SqlServer => (icon::DATABASE, "Microsoft SQL Server 2012+ · 1433"),
        DatabaseEngine::CockroachDb => (icon::CLOUD, "CockroachDB self-hosted & Cloud · 26257"),
        DatabaseEngine::Sqlite => (icon::FILE, "Local .db / .sqlite file · no server"),
    }
}

const SQLITE_EXTENSIONS: [&str; 4] = ["db", "sqlite", "sqlite3", "db3"];

fn render_database_file_field(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState, full_w: f32) {
    field_label(ui, p, "Database File");
    let button_w = 96.0;
    let path_w = (full_w - button_w * 2.0 - 16.0).max(160.0);
    ui.horizontal(|ui| {
        styled_text_input(
            ui,
            p,
            "srv_sqlite_file",
            &mut state.database_file,
            "/path/to/app.db or :memory:",
            path_w,
        );
        if secondary_button(ui, p, icon::FOLDER_OPEN, "Browse", true).clicked() {
            if let Some(file) = rfd::FileDialog::new()
                .add_filter("SQLite database", &SQLITE_EXTENSIONS)
                .add_filter("All files", &["*"])
                .pick_file()
            {
                state.database_file = file.display().to_string();
            }
        }
        if secondary_button(ui, p, icon::FILE_PLUS, "New", true)
            .on_hover_text("Create a new empty SQLite database file")
            .clicked()
        {
            if let Some(file) = rfd::FileDialog::new()
                .add_filter("SQLite database", &SQLITE_EXTENSIONS)
                .set_file_name("database.db")
                .save_file()
            {
                state.database_file = file.display().to_string();
            }
        }
    });
    ui.add_space(6.0);
    caption(
        ui,
        p,
        "The file is created on first connect if it does not exist. Foreign keys are enforced (PRAGMA foreign_keys = ON).",
    );
    if state.name.trim().is_empty() {
        if let Some(file_name) = std::path::Path::new(state.database_file.trim())
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
        {
            state.name = file_name;
        }
    }
}

fn render_security_tab(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState) {
    let full_w = ui.available_width();
    let gap = 10.0;

    if state.engine.is_file_based() {
        render_safety_section(ui, p, state);
        return;
    }

    section_heading(ui, p, "Transport Security (TLS)");
    ui.add_space(6.0);
    let card_w = (full_w - gap) / 2.0;
    let tls_modes = TlsMode::all();
    for pair in tls_modes.chunks(2) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &mode in pair {
                let desc = match mode {
                    TlsMode::Disabled => "Plaintext TCP without encryption",
                    TlsMode::Preferred => "Encrypt if server supports TLS",
                    TlsMode::Required => "Require TLS (skip CA verify)",
                    TlsMode::VerifyCa => "Require TLS + verify CA chain",
                    TlsMode::VerifyIdentity => "Strict CA + hostname verification",
                };
                if option_card(ui, p, icon::SHIELD_CHECK, mode.label(), desc, state.tls == mode, card_w).clicked() {
                    state.tls = mode;
                }
            }
        });
        ui.add_space(6.0);
    }

    if matches!(state.tls, TlsMode::VerifyCa | TlsMode::VerifyIdentity) {
        ui.add_space(6.0);
        field_label(ui, p, "CA Certificate PEM");
        let browse_w = 96.0;
        let path_w = (full_w - browse_w - 8.0).max(160.0);
        ui.horizontal(|ui| {
            styled_text_input(ui, p, "srv_ca_cert", &mut state.ca_cert_path, "/path/to/ca.pem", path_w);
            if secondary_button(ui, p, icon::FOLDER_OPEN, "Browse", true).clicked() {
                if let Some(f) = rfd::FileDialog::new().pick_file() {
                    state.ca_cert_path = f.display().to_string();
                }
            }
        });
    }

    ui.add_space(12.0);
    render_safety_section(ui, p, state);
}

fn render_safety_section(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState) {
    section_heading(ui, p, "Safety & Paging");
    ui.add_space(6.0);
    toggle_card(
        ui,
        p,
        &mut state.read_only,
        "Read-Only Guard",
        "Prevents accidental INSERT, UPDATE, DELETE, inline edits, and DDL changes on this server.",
    );

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        field_label(ui, p, "Default Page Size");
        ui.add_space(10.0);
        segmented_tabs(
            ui,
            p,
            &mut state.page_size,
            &[
                (50u32, "", "50"),
                (100, "", "100"),
                (200, "", "200"),
                (500, "", "500"),
                (1000, "", "1,000"),
            ],
        );
        caption(ui, p, "rows / page");
    });
}

fn render_ssh_tab(ui: &mut egui::Ui, p: Palette, state: &mut ServerModalState) {
    let full_w = ui.available_width();
    let gap = 12.0;

    if state.engine.is_file_based() {
        caption(ui, p, "SQLite opens a local file, so an SSH tunnel does not apply.");
        return;
    }

    toggle_card(
        ui,
        p,
        &mut state.ssh_enabled,
        "Connect through SSH Tunnel",
        "Forward database TCP traffic securely through a jump host or bastion server.",
    );

    if !state.ssh_enabled {
        ui.add_space(10.0);
        caption(
            ui,
            p,
            "Enable SSH Tunnel above to configure bastion host, port, username, and private key.",
        );
        return;
    }

    ui.add_space(14.0);
    let port_w = 110.0;
    let host_w = (full_w - gap - port_w).max(140.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(host_w);
            field_label(ui, p, "SSH Bastion Host");
            styled_text_input(ui, p, "ssh_host", &mut state.ssh_host, "bastion.example.com", host_w);
        });
        ui.vertical(|ui| {
            ui.set_width(port_w);
            field_label(ui, p, "SSH Port");
            styled_text_input(ui, p, "ssh_port", &mut state.ssh_port, "22", port_w);
        });
    });

    ui.add_space(12.0);
    field_label(ui, p, "SSH Username");
    styled_text_input(ui, p, "ssh_user", &mut state.ssh_user, "ubuntu", full_w);

    ui.add_space(12.0);
    field_label(ui, p, "Private Identity Key");
    let browse_w = 96.0;
    let path_w = (full_w - browse_w - 8.0).max(160.0);
    ui.horizontal(|ui| {
        styled_text_input(ui, p, "ssh_key", &mut state.ssh_key, "~/.ssh/id_ed25519", path_w);
        if secondary_button(ui, p, icon::FOLDER_OPEN, "Browse", true).clicked() {
            if let Some(f) = rfd::FileDialog::new().pick_file() {
                state.ssh_key = f.display().to_string();
            }
        }
    });
}

fn format_u64_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::format_u64_commas;

    #[test]
    fn formats_u64_with_thousands_commas() {
        assert_eq!(format_u64_commas(0), "0");
        assert_eq!(format_u64_commas(42), "42");
        assert_eq!(format_u64_commas(1_234), "1,234");
        assert_eq!(format_u64_commas(12_345_678), "12,345,678");
    }
}

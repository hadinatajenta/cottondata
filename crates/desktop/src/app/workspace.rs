use super::query_tab::BottomDeckTab;
use super::{CottonDataApp, ToastKind};
use crate::theme::{Palette, GUTTER, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui_kit::{banner, caption, card_frame, document_tab, icon, icon_button, icon_text, underline_tab};
use eframe::egui::{self, text::CCursor, text::CCursorRange, CornerRadius, Margin, Shape, Stroke};
use std::time::{Duration, Instant};

const RESULT_TABS: [(BottomDeckTab, &str, &str); 6] = [
    (BottomDeckTab::DataGrid, icon::ROWS, "Data Grid"),
    (BottomDeckTab::DdlInspector, icon::CODE, "DDL & Indexes"),
    (BottomDeckTab::ExplainPlan, icon::CHART_BAR, "Explain Plan"),
    (BottomDeckTab::Monitor, icon::GAUGE, "Processlist & Health"),
    (BottomDeckTab::History, icon::CLOCK_COUNTER_CLOCKWISE, "History"),
    (BottomDeckTab::Snippets, icon::BOOKMARK_SIMPLE, "Saved Queries"),
];

const TOAST_WIDTH: f32 = 380.0;
const TOAST_EDGE_OFFSET: f32 = 16.0;
const TOAST_TOP_OFFSET: f32 = 42.0;

impl CottonDataApp {
    fn render_toast_overlay(&mut self, ctx: &egui::Context, panel_rect: egui::Rect, palette: Palette) {
        let Some(toast) = self.toast_banner.clone() else {
            return;
        };
        let now = Instant::now();
        let (tone, glyph) = match toast.kind {
            ToastKind::Success => (palette.success, icon::CHECK_CIRCLE),
            ToastKind::Info => (palette.accent, icon::INFO),
            ToastKind::Warning => (palette.warning, icon::WARNING),
            ToastKind::Error => (palette.danger, icon::WARNING),
        };
        let toast_width = TOAST_WIDTH.min(panel_rect.width() - TOAST_EDGE_OFFSET * 2.0).max(160.0);
        let anchor = panel_rect.right_top() + egui::vec2(-TOAST_EDGE_OFFSET, TOAST_TOP_OFFSET);
        let state = egui::Area::new(egui::Id::new("toast_overlay"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(anchor)
            .interactable(true)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(palette.bg_card)
                    .corner_radius(CornerRadius::same(RADIUS_CONTROL))
                    .shadow(ctx.style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_width(toast_width);
                        banner(ui, palette, tone, glyph, &toast.message, true)
                    })
                    .inner
            })
            .inner;

        if state.dismissed {
            self.toast_banner = None;
        } else if state.hovered {
            if let Some(active) = self.toast_banner.as_mut() {
                active.created_at = now;
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        } else if let Some(remaining) = toast.remaining(now).filter(|left| !left.is_zero()) {
            ctx.request_repaint_after(remaining);
        } else {
            self.toast_banner = None;
            ctx.request_repaint();
        }
    }

    pub(super) fn render_workspace(&mut self, ctx: &egui::Context, palette: Palette) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_backdrop)
                    .inner_margin(Margin::same(GUTTER)),
            )
            .show(ctx, |ui| {
                self.render_toast_overlay(ctx, ui.max_rect(), palette);

                let show_sql_editor = self.tabs[self.active_tab_idx].show_sql_editor;
                if show_sql_editor {
                    card_frame(palette).inner_margin(Margin::ZERO).show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        self.render_document_tabs(ui, palette);
                        egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                            self.render_sql_editor_section(ui, palette);
                        });
                    });

                    let (splitter_rect, splitter_resp) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 12.0),
                        egui::Sense::click_and_drag(),
                    );
                    let is_active_drag = splitter_resp.hovered() || splitter_resp.dragged();
                    if is_active_drag {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                    }
                    let grip_color = if is_active_drag { palette.accent } else { palette.border };
                    let handle = egui::Rect::from_center_size(splitter_rect.center(), egui::vec2(56.0, 4.0));
                    ui.painter().rect_filled(handle, CornerRadius::same(2), grip_color);
                    if splitter_resp.double_clicked() {
                        self.editor_height = 220.0;
                        self.mark_session_dirty();
                    } else if splitter_resp.dragged() {
                        let max_h = (ctx.screen_rect().height() * 0.70).max(280.0);
                        self.editor_height = (self.editor_height + splitter_resp.drag_delta().y).clamp(100.0, max_h);
                    }
                    if splitter_resp.drag_stopped() {
                        self.mark_session_dirty();
                    }
                    splitter_resp.on_hover_text("Drag to resize SQL editor height · Double-click to reset");

                    card_frame(palette).inner_margin(Margin::ZERO).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.render_result_tabs(ui, palette);
                        egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.render_result_content(ui, palette);
                        });
                    });
                } else {
                    card_frame(palette).inner_margin(Margin::ZERO).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.render_document_tabs(ui, palette);
                        self.render_result_tabs(ui, palette);
                        egui::Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| {
                            ui.set_min_size(ui.available_size());
                            self.render_result_content(ui, palette);
                        });
                    });
                }
            });
    }

    fn render_document_tabs(&mut self, ui: &mut egui::Ui, palette: Palette) {
        enum TabContextAction {
            StartRename(usize),
            Duplicate(usize),
            NewConsole,
            Close(usize),
            CloseOthers(usize),
            CloseToRight(usize),
        }

        let strip_background = ui.painter().add(Shape::Noop);
        let mut clicked_tab = None;
        let mut closed_tab = None;
        let mut is_new_console_requested = false;
        let mut ctx_action: Option<TabContextAction> = None;
        let mut commit_rename: Option<(u64, String)> = None;
        let mut cancel_rename = false;

        let strip = egui::Frame::new()
            .inner_margin(Margin {
                left: 8,
                right: 8,
                top: 6,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    egui::ScrollArea::horizontal()
                        .id_salt("document_tab_strip")
                        .max_width(ui.available_width() - 32.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let tab_count = self.tabs.len();
                                let is_closable = tab_count > 1;
                                for (idx, tab) in self.tabs.iter().enumerate() {
                                    let is_renaming = self
                                        .tab_rename_state
                                        .as_ref()
                                        .is_some_and(|(id, _, _)| *id == tab.id);
                                    if is_renaming {
                                        if let Some((rename_id, draft, needs_focus)) =
                                            self.tab_rename_state.as_mut()
                                        {
                                            let rename_id = *rename_id;
                                            let frame_resp = egui::Frame::new()
                                                .fill(palette.bg_card)
                                                .stroke(Stroke::new(1.0, palette.accent))
                                                .corner_radius(CornerRadius {
                                                    nw: 8,
                                                    ne: 8,
                                                    sw: 0,
                                                    se: 0,
                                                })
                                                .inner_margin(Margin::symmetric(8, 5))
                                                .show(ui, |ui| {
                                                    let input_id = egui::Id::new(("tab_rename_input", rename_id));
                                                    let mut output = egui::TextEdit::singleline(draft)
                                                        .id(input_id)
                                                        .desired_width(136.0)
                                                        .frame(false)
                                                        .show(ui);
                                                    if *needs_focus {
                                                        output.response.request_focus();
                                                        let char_len = draft.chars().count();
                                                        output.state.cursor.set_char_range(Some(CCursorRange::two(
                                                            CCursor::new(0),
                                                            CCursor::new(char_len),
                                                        )));
                                                        output.state.store(ui.ctx(), input_id);
                                                        *needs_focus = false;
                                                    } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                                        cancel_rename = true;
                                                    } else if (output.response.has_focus()
                                                        && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                                                        || output.response.lost_focus()
                                                    {
                                                        commit_rename = Some((rename_id, draft.clone()));
                                                    }
                                                });
                                            let _ = frame_resp;
                                        }
                                        continue;
                                    }

                                    let is_console = tab.bound_table.is_none();
                                    let glyph = if is_console {
                                        icon::TERMINAL_WINDOW
                                    } else {
                                        icon::TABLE
                                    };
                                    let dirty_mark = if tab.mutator.has_changes() { "• " } else { "" };
                                    let label = match tab.slot {
                                        Some(slot) => {
                                            let display_num = self
                                                .registry
                                                .display_number_of(slot)
                                                .unwrap_or_else(|| slot.display_number());
                                            format!("{dirty_mark}#{display_num} {}", tab.title)
                                        }
                                        None => format!("{dirty_mark}{}", tab.title),
                                    };
                                    let env_accent = tab
                                        .slot
                                        .and_then(|s| self.registry.get(s))
                                        .map(|sl| {
                                            let [r, g, b] = sl.profile.env_display_rgb();
                                            egui::Color32::from_rgb(r, g, b)
                                        });
                                    let response = ui
                                        .push_id(tab.id, |ui| {
                                            document_tab(
                                                ui,
                                                palette,
                                                glyph,
                                                &label,
                                                idx == self.active_tab_idx,
                                                is_closable,
                                                env_accent,
                                            )
                                        })
                                        .inner;
                                    if response.is_close_clicked {
                                        closed_tab = Some(idx);
                                    } else if response.response.double_clicked() {
                                        ctx_action = Some(TabContextAction::StartRename(idx));
                                    } else if response.is_clicked {
                                        clicked_tab = Some(idx);
                                    }
                                    response.response.context_menu(|ui| {
                                        ui.set_min_width(190.0);
                                        if ui
                                            .add(
                                                egui::Button::new(icon_text(
                                                    icon::PENCIL_SIMPLE,
                                                    palette.accent,
                                                    "Rename tab",
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::StartRename(idx));
                                            ui.close_menu();
                                        }
                                        let dup_label = if is_console {
                                            "Duplicate console"
                                        } else {
                                            "Open SQL in new console"
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(icon_text(
                                                    icon::COPY,
                                                    palette.text_muted,
                                                    dup_label,
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::Duplicate(idx));
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(icon_text(
                                                    icon::PLUS,
                                                    palette.text_muted,
                                                    "New console",
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::NewConsole);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(
                                                is_closable,
                                                egui::Button::new(icon_text(
                                                    icon::X,
                                                    palette.text_muted,
                                                    "Close tab",
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::Close(idx));
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add_enabled(
                                                tab_count > 1,
                                                egui::Button::new(icon_text(
                                                    icon::X,
                                                    palette.text_muted,
                                                    "Close other tabs",
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::CloseOthers(idx));
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add_enabled(
                                                idx + 1 < tab_count,
                                                egui::Button::new(icon_text(
                                                    icon::X,
                                                    palette.text_muted,
                                                    "Close tabs to the right",
                                                    palette.text_primary,
                                                    13.0,
                                                ))
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            ctx_action = Some(TabContextAction::CloseToRight(idx));
                                            ui.close_menu();
                                        }
                                    });
                                }
                            });
                        });
                    is_new_console_requested = icon_button(ui, palette, icon::PLUS, "New console").clicked();
                });
            });

        let strip_rect = strip.response.rect;
        let card_radius = CornerRadius {
            nw: RADIUS_CARD,
            ne: RADIUS_CARD,
            sw: 0,
            se: 0,
        };
        ui.painter().set(
            strip_background,
            Shape::Vec(vec![
                Shape::rect_filled(strip_rect.shrink(1.0), card_radius, palette.bg_surface),
                Shape::hline(
                    strip_rect.x_range(),
                    strip_rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.border),
                ),
            ]),
        );

        if cancel_rename {
            self.tab_rename_state = None;
        } else if let Some((tab_id, new_title)) = commit_rename {
            self.tab_rename_state = None;
            let trimmed = new_title.trim();
            if !trimmed.is_empty() {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.title = trimmed.to_string();
                }
                self.persist_sessions_now();
            }
        }

        if let Some(action) = ctx_action {
            match action {
                TabContextAction::StartRename(idx) => {
                    if let Some(tab) = self.tabs.get(idx) {
                        let id = tab.id;
                        let title = tab.title.clone();
                        self.activate_tab(idx);
                        self.tab_rename_state = Some((id, title, true));
                    }
                }
                TabContextAction::Duplicate(idx) => {
                    self.duplicate_console_tab(idx);
                }
                TabContextAction::NewConsole => {
                    self.open_console_tab();
                }
                TabContextAction::Close(idx) => {
                    self.close_tab(idx);
                }
                TabContextAction::CloseOthers(idx) => {
                    self.close_other_tabs(idx);
                }
                TabContextAction::CloseToRight(idx) => {
                    self.close_tabs_to_right(idx);
                }
            }
        } else {
            if let Some(idx) = clicked_tab {
                self.activate_tab(idx);
            }
            if let Some(idx) = closed_tab {
                self.close_tab(idx);
            }
        }
        if is_new_console_requested {
            self.open_console_tab();
        }
    }

    fn render_result_tabs(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let tabs_row = egui::Frame::new().inner_margin(Margin::symmetric(8, 0)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (deck_tab, glyph, title) in RESULT_TABS {
                    let label = match deck_tab {
                        BottomDeckTab::History => format!("{title} ({})", self.history.len()),
                        BottomDeckTab::Snippets => format!("{title} ({})", self.snippets_store.items.len()),
                        _ => title.to_string(),
                    };
                    if underline_tab(ui, palette, glyph, &label, self.bottom_tab == deck_tab).clicked() {
                        self.select_result_tab(deck_tab);
                    }
                }
            });
        });
        let row_rect = tabs_row.response.rect;
        ui.painter()
            .hline(row_rect.x_range(), row_rect.bottom(), Stroke::new(1.0, palette.divider));
    }

    fn select_result_tab(&mut self, deck_tab: BottomDeckTab) {
        self.bottom_tab = deck_tab;
        if deck_tab != BottomDeckTab::Monitor {
            return;
        }
        if let Some(slot) = self.active_slot {
            self.request_monitor_refresh(slot);
        }
    }

    fn render_result_content(&mut self, ui: &mut egui::Ui, palette: Palette) {
        match self.bottom_tab {
            BottomDeckTab::DataGrid => self.render_data_grid(ui, palette),
            BottomDeckTab::DdlInspector => self.render_ddl_view(ui, palette),
            BottomDeckTab::ExplainPlan => self.render_explain_view(ui, palette),
            BottomDeckTab::Monitor => self.render_monitor_view(ui, palette),
            BottomDeckTab::History => self.render_history_view(ui, palette),
            BottomDeckTab::Snippets => self.render_snippets_view(ui, palette),
        }
    }

    pub(super) fn render_status_bar(&self, ctx: &egui::Context, palette: Palette) {
        egui::TopBottomPanel::bottom("status_bar")
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(palette.bg_backdrop).inner_margin(Margin {
                left: 14,
                right: 14,
                top: 0,
                bottom: 6,
            }))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let runtime = self
                        .active_slot
                        .and_then(|slot_id| self.registry.get(slot_id))
                        .and_then(|slot| slot.runtime.as_ref().map(|runtime| (slot.profile.engine, runtime)));
                    match runtime {
                        Some((engine, runtime)) => {
                            ui.label(icon_text(
                                icon::PLUGS_CONNECTED,
                                palette.success,
                                &format!("{} {}", engine.label(), runtime.version),
                                palette.text_muted,
                                11.5,
                            ));
                            caption(ui, palette, format!("connection #{}", runtime.connection_id));
                            if runtime.in_transaction {
                                caption(ui, palette, "transaction open");
                            }
                        }
                        None => {
                            ui.label(icon_text(
                                icon::PLUG,
                                palette.text_muted,
                                "Not connected",
                                palette.text_muted,
                                11.5,
                            ));
                        }
                    }
                    let session_name = &self.sessions_store.active_session().name;
                    let save_state = if self.session_dirty_since.is_some() {
                        "saving…"
                    } else {
                        "saved"
                    };
                    caption(
                        ui,
                        palette,
                        format!("· Session: {session_name} ({} tabs, {save_state})", self.tabs.len()),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let stats = self.memory_budget.stats();
                        let used_mebibytes = stats.used_bytes as f64 / (1024.0 * 1024.0);
                        let limit_mebibytes = stats.limit_bytes / (1024 * 1024);
                        ui.label(icon_text(
                            icon::MEMORY,
                            palette.text_muted,
                            &format!("Grid memory {used_mebibytes:.2} / {limit_mebibytes} MiB"),
                            palette.text_muted,
                            11.5,
                        ));
                    });
                });
            });
    }
}

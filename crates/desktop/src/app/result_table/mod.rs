mod cells;
mod context_menu;

use super::query_tab::{InlineCellEditor, InlineCommitMove};
use super::row_selection::{RowSelectMode, RowSelection};
use crate::column_glyph::column_type_glyph;
use crate::theme::Palette;
use crate::ui_kit::{icon, icon_text};
pub(super) use cells::{compute_column_widths, compute_single_column_width};
use cells::{append_text, modified_cell_tooltip, render_data_cell_with_fk, row_badge, single_line_galley};
use context_menu::render_cell_context_menu;
use cottondata_grid::{ColumnarPage, Editability, ExportFormat, SortDirection, StagedMutator};
use cottondata_introspect::{ForeignKeyInfo, InboundForeignKeyInfo, TableDetail};
use eframe::egui::{self, text::LayoutJob, Align2, FontId, Rect, RichText, Sense, Stroke, Ui};

const ROW_NUMBER_WIDTH: f32 = 56.0;
const HEADER_HEIGHT: f32 = 30.0;
const ROW_HEIGHT: f32 = 26.0;
const CELL_PADDING_X: f32 = 8.0;
const CELL_FONT_SIZE: f32 = 12.0;
const SORT_ICON_RESERVE: f32 = 18.0;
const HOVER_PREVIEW_MIN_CHARS: usize = 80;
const HOVER_PREVIEW_MAX_CHARS: usize = 2000;

pub(super) struct ResultTableView<'a> {
    pub(super) palette: Palette,
    pub(super) tab_id: u64,
    pub(super) page: &'a ColumnarPage,
    pub(super) visible_rows: Option<&'a [usize]>,
    pub(super) mutator: &'a StagedMutator,
    pub(super) focused_cell: Option<(usize, usize)>,
    pub(super) row_selection: &'a RowSelection,
    pub(super) selected_row_count: usize,
    pub(super) column_widths: &'a [f32],
    pub(super) pinned_columns: &'a [usize],
    pub(super) order_by: Option<&'a (String, SortDirection)>,
    pub(super) is_sortable: bool,
    pub(super) editability: &'a Editability,
    pub(super) table_detail: Option<&'a TableDetail>,
}

impl<'a> ResultTableView<'a> {
    pub(super) fn is_column_pinned(&self, column: usize) -> bool {
        self.pinned_columns.contains(&column)
    }
    pub(super) fn outbound_fk_for_column(&self, column: usize) -> Option<&'a ForeignKeyInfo> {
        let detail = self.table_detail?;
        let col_meta = self.page.columns.get(column)?;
        let col_name = col_meta.sql_column_name();
        detail
            .foreign_keys
            .iter()
            .find(|fk| fk.column_name.eq_ignore_ascii_case(col_name))
    }

    pub(super) fn inbound_fks_for_column(&self, column: usize) -> Vec<&'a InboundForeignKeyInfo> {
        let Some(detail) = self.table_detail else {
            return Vec::new();
        };
        let Some(col_meta) = self.page.columns.get(column) else {
            return Vec::new();
        };
        let col_name = col_meta.sql_column_name();
        detail
            .inbound_foreign_keys
            .iter()
            .filter(|fk| fk.target_column.eq_ignore_ascii_case(col_name))
            .collect()
    }
}

pub(super) enum TableAction {
    SelectCell {
        row: usize,
        column: usize,
        mode: RowSelectMode,
    },
    SelectRow {
        row: usize,
        mode: RowSelectMode,
    },
    StartInlineEdit {
        row: usize,
        column: usize,
    },
    CommitInlineEdit(InlineCommitMove),
    CancelInlineEdit,
    PromoteInlineToInspector,
    SetCellNull {
        row: usize,
        column: usize,
    },
    SetCellDefault {
        row: usize,
        column: usize,
    },
    RevertCell {
        row: usize,
        column: usize,
    },
    RevertRow {
        row: usize,
    },
    CloneRow {
        row: usize,
    },
    ToggleDeleteRow {
        row: usize,
    },
    OpenInspector {
        row: usize,
        column: usize,
    },
    OpenRecordView {
        row: usize,
    },
    CompareSelectedRows(usize, usize),
    QuickFilterValue {
        row: usize,
        column: usize,
        negate: bool,
    },
    NavigateFk {
        target_schema: String,
        target_table: String,
        target_column: String,
        row: usize,
        column: usize,
    },
    CopyColumnAsIn {
        row: usize,
        column: usize,
    },
    CopyValue {
        row: usize,
        column: usize,
    },
    CopyRows(ExportFormat),
    SelectAll,
    TogglePinColumn(usize),
    UnpinAllColumns,
}

#[derive(Default)]
pub(super) struct ResultTableInteraction {
    pub(super) action: Option<TableAction>,
    pub(super) clicked_header: Option<usize>,
    pub(super) header_sort_override: Option<(usize, Option<SortDirection>)>,
    pub(super) autofit_all_columns: bool,
    pub(super) reset_column_widths: bool,
    pub(super) toggle_pin_column: Option<usize>,
    pub(super) unpin_all_columns: bool,
    pub(super) resized_column: Option<(usize, f32)>,
    pub(super) autofit_column: Option<usize>,
    pub(super) reached_scroll_bottom: bool,
}

pub(super) fn render_result_table(
    ui: &mut Ui,
    view: &ResultTableView,
    mut inline_editor: Option<&mut InlineCellEditor>,
) -> ResultTableInteraction {
    let mut interaction = ResultTableInteraction::default();
    let total_width = ROW_NUMBER_WIDTH + view.column_widths.iter().sum::<f32>();
    let visible_page_rows = view.visible_rows.map_or(view.page.row_count, |rows| rows.len());
    let total_rows = visible_page_rows + view.mutator.inserted_rows().len();
    let outbound_fk_by_col: Vec<bool> = (0..view.page.columns.len())
        .map(|col| view.outbound_fk_for_column(col).is_some())
        .collect();
    let offset_memory_id = egui::Id::new(("result_table_offset_x", view.tab_id));
    let previous_offset_x = ui
        .ctx()
        .data(|memory| memory.get_temp::<f32>(offset_memory_id))
        .unwrap_or(0.0);

    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        egui::ScrollArea::horizontal()
            .id_salt(("result_table_header", view.tab_id))
            .horizontal_scroll_offset(previous_offset_x)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .enable_scrolling(false)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                paint_header_row(ui, view, total_width, &mut interaction);
            });

        let mut last_rendered_row = 0usize;
        let body = egui::ScrollArea::both()
            .id_salt(("result_table_body", view.tab_id))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .auto_shrink([false, false])
            .show_rows(ui, ROW_HEIGHT, total_rows, |ui, row_range| {
                last_rendered_row = row_range.end;
                for visual_row in row_range {
                    let logical_row = if visual_row < visible_page_rows {
                        view.visible_rows.map_or(visual_row, |rows| rows[visual_row])
                    } else {
                        view.page.row_count + (visual_row - visible_page_rows)
                    };
                    if let Some(action) = paint_body_row(
                        ui,
                        view,
                        logical_row,
                        total_width,
                        &outbound_fk_by_col,
                        inline_editor.as_deref_mut(),
                    ) {
                        interaction.action = Some(action);
                    }
                }
            });

        const SCROLL_FETCH_THRESHOLD_ROWS: usize = 12;
        let can_scroll_vertically = body.content_size.y > body.inner_rect.height() + ROW_HEIGHT;
        interaction.reached_scroll_bottom = total_rows > 0
            && can_scroll_vertically
            && body.state.offset.y > 0.0
            && last_rendered_row.saturating_add(SCROLL_FETCH_THRESHOLD_ROWS) >= total_rows;

        let current_offset_x = body.state.offset.x;
        if (current_offset_x - previous_offset_x).abs() > f32::EPSILON {
            ui.ctx()
                .data_mut(|memory| memory.insert_temp(offset_memory_id, current_offset_x));
            ui.ctx().request_repaint();
        }
    });
    interaction
}

struct RowColumnLayout {
    frozen_origin_x: f32,
    frozen_right_x: f32,
    offset_x: f32,
    pinned: Vec<(usize, Rect)>,
    unpinned: Vec<(usize, Rect)>,
}

fn compute_row_column_layout(
    row_rect: Rect,
    clip: Rect,
    column_widths: &[f32],
    pinned_columns: &[usize],
) -> RowColumnLayout {
    let offset_x = (clip.left() - row_rect.left()).max(0.0);
    let frozen_origin_x = row_rect.left() + offset_x;

    let mut pinned = Vec::with_capacity(pinned_columns.len());
    let mut px = frozen_origin_x + ROW_NUMBER_WIDTH;
    for &col_idx in pinned_columns {
        if let Some(&width) = column_widths.get(col_idx) {
            let rect = Rect::from_min_size(egui::pos2(px, row_rect.top()), egui::vec2(width, row_rect.height()));
            pinned.push((col_idx, rect));
            px += width;
        }
    }
    let frozen_right_x = px;
    let frozen_total_w = frozen_right_x - frozen_origin_x;

    let mut unpinned = Vec::with_capacity(column_widths.len());
    let mut ux = row_rect.left() + frozen_total_w;
    for (col_idx, &width) in column_widths.iter().enumerate() {
        if pinned_columns.contains(&col_idx) {
            continue;
        }
        let rect = Rect::from_min_size(egui::pos2(ux, row_rect.top()), egui::vec2(width, row_rect.height()));
        if rect.right() > frozen_right_x && rect.left() <= clip.right() {
            unpinned.push((col_idx, rect));
        }
        ux += width;
    }

    RowColumnLayout {
        frozen_origin_x,
        frozen_right_x,
        offset_x,
        pinned,
        unpinned,
    }
}

fn paint_header_row(ui: &mut Ui, view: &ResultTableView, total_width: f32, interaction: &mut ResultTableInteraction) {
    let palette = view.palette;
    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(total_width, HEADER_HEIGHT), Sense::hover());
    let base_clip = ui.clip_rect();
    let layout = compute_row_column_layout(row_rect, base_clip, view.column_widths, view.pinned_columns);
    let mut resizing_column = None;

    let unpinned_clip = base_clip.intersect(Rect::from_min_max(
        egui::pos2(layout.frozen_right_x, row_rect.top()),
        egui::pos2(base_clip.right(), row_rect.bottom()),
    ));
    if unpinned_clip.width() > 0.5 {
        ui.scope_builder(egui::UiBuilder::new().max_rect(row_rect), |ui| {
            ui.set_clip_rect(unpinned_clip);
            ui.painter().rect_filled(unpinned_clip, 0.0, palette.bg_surface);
            for &(column_index, cell_rect) in &layout.unpinned {
                if let Some(x) = paint_header_cell(ui, view, column_index, cell_rect, unpinned_clip, false, interaction)
                {
                    resizing_column = Some(x);
                }
            }
            let stroke = Stroke::new(1.0, palette.divider);
            for &(_, cell_rect) in &layout.unpinned {
                ui.painter().vline(cell_rect.right() - 0.5, row_rect.y_range(), stroke);
            }
        });
    }

    let frozen_rect = Rect::from_min_max(
        egui::pos2(layout.frozen_origin_x, row_rect.top()),
        egui::pos2(layout.frozen_right_x, row_rect.bottom()),
    );
    let frozen_clip = base_clip.intersect(frozen_rect);
    if frozen_clip.width() > 0.5 {
        ui.scope_builder(egui::UiBuilder::new().max_rect(frozen_rect), |ui| {
            ui.set_clip_rect(frozen_clip);
            ui.painter().rect_filled(frozen_rect, 0.0, palette.bg_surface);
            ui.painter().text(
                egui::pos2(layout.frozen_origin_x + ROW_NUMBER_WIDTH / 2.0, row_rect.center().y),
                Align2::CENTER_CENTER,
                icon::HASH,
                FontId::proportional(CELL_FONT_SIZE),
                palette.text_muted,
            );
            for &(column_index, cell_rect) in &layout.pinned {
                if let Some(x) = paint_header_cell(ui, view, column_index, cell_rect, frozen_clip, true, interaction) {
                    resizing_column = Some(x);
                }
            }
            let stroke = Stroke::new(1.0, palette.divider);
            ui.painter().vline(
                layout.frozen_origin_x + ROW_NUMBER_WIDTH - 0.5,
                row_rect.y_range(),
                stroke,
            );
            for &(_, cell_rect) in &layout.pinned {
                ui.painter().vline(cell_rect.right() - 0.5, row_rect.y_range(), stroke);
            }
        });
    }

    if !layout.pinned.is_empty() && layout.frozen_right_x <= base_clip.right() {
        ui.painter().vline(
            layout.frozen_right_x - 0.5,
            row_rect.y_range(),
            Stroke::new(1.5, palette.border),
        );
        if layout.offset_x > 1.0 {
            let shadow_rect = Rect::from_min_max(
                egui::pos2(layout.frozen_right_x, row_rect.top()),
                egui::pos2((layout.frozen_right_x + 4.0).min(base_clip.right()), row_rect.bottom()),
            );
            ui.painter()
                .rect_filled(shadow_rect, 0.0, egui::Color32::from_black_alpha(18));
        }
    }
    if let Some(x) = resizing_column {
        ui.painter().vline(x, row_rect.y_range(), Stroke::new(2.0, palette.accent));
    }
    ui.painter().hline(
        row_rect.x_range(),
        row_rect.bottom() - 0.5,
        Stroke::new(1.0, palette.border),
    );
}

fn paint_header_cell(
    ui: &mut Ui,
    view: &ResultTableView,
    column_index: usize,
    cell_rect: Rect,
    clip_bounds: Rect,
    is_pinned: bool,
    interaction: &mut ResultTableInteraction,
) -> Option<f32> {
    let palette = view.palette;
    let column = &view.page.columns[column_index];
    let mut resizing_x = None;

    let resize_rect = Rect::from_min_max(
        egui::pos2((cell_rect.right() - 4.0).max(cell_rect.left()), cell_rect.top()),
        egui::pos2(cell_rect.right() + 3.0, cell_rect.bottom()),
    )
    .intersect(clip_bounds);
    let mut is_resizing = false;
    if resize_rect.width() > 0.5 {
        let resize_resp = ui.interact(
            resize_rect,
            ui.id().with(("header_resize", view.tab_id, column_index)),
            Sense::click_and_drag(),
        );
        is_resizing = resize_resp.hovered() || resize_resp.dragged();
        if is_resizing {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            resizing_x = Some(cell_rect.right() - 0.5);
        }
        if resize_resp.double_clicked() {
            interaction.autofit_column = Some(column_index);
        } else if resize_resp.dragged() {
            let new_width = (cell_rect.width() + resize_resp.drag_delta().x).clamp(48.0, 720.0);
            interaction.resized_column = Some((column_index, new_width));
        }
    }

    let click_rect = Rect::from_min_max(
        cell_rect.min,
        egui::pos2((cell_rect.right() - 4.0).max(cell_rect.left()), cell_rect.bottom()),
    )
    .intersect(clip_bounds);
    if click_rect.width() <= 0.5 {
        return resizing_x;
    }
    let response = ui.interact(
        click_rect,
        ui.id().with(("header", view.tab_id, column_index)),
        Sense::click(),
    );
    let active_sort_dir = match view.order_by {
        Some((name, dir))
            if name.eq_ignore_ascii_case(&column.name)
                || name.eq_ignore_ascii_case(column.sql_column_name()) =>
        {
            Some(*dir)
        }
        _ => None,
    };
    let is_hovered = response.hovered() && !is_resizing;
    if active_sort_dir.is_some() {
        ui.painter()
            .rect_filled(cell_rect, 0.0, palette.accent_soft.gamma_multiply(0.45));
    } else if is_pinned {
        ui.painter()
            .rect_filled(cell_rect, 0.0, palette.accent_soft.gamma_multiply(0.18));
    }
    if is_hovered && view.is_sortable {
        ui.painter().rect_filled(cell_rect, 0.0, palette.bg_hover);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let (glyph, glyph_color) = if column.is_primary_key {
        (icon::KEY, palette.warning)
    } else {
        (column_type_glyph(&column.type_name), palette.text_muted)
    };
    let sort_indicator = match active_sort_dir {
        Some(SortDirection::Desc) => Some((icon::SORT_DESCENDING, palette.accent)),
        Some(SortDirection::Asc) => Some((icon::SORT_ASCENDING, palette.accent)),
        None if view.is_sortable && is_hovered => Some((icon::ARROWS_DOWN_UP, palette.text_muted)),
        None => None,
    };
    let sort_reserve = if sort_indicator.is_some() {
        SORT_ICON_RESERVE
    } else {
        0.0
    };
    let pin_reserve = if is_pinned { 15.0 } else { 0.0 };
    let mut job = LayoutJob::default();
    let header_font = FontId::proportional(CELL_FONT_SIZE);
    append_text(&mut job, glyph, header_font.clone(), glyph_color, 0.0);
    let name_color = if active_sort_dir.is_some() {
        palette.accent
    } else {
        palette.text_primary
    };
    append_text(&mut job, &column.name, header_font, name_color, 6.0);
    let max_label_w = (cell_rect.width() - CELL_PADDING_X * 2.0 - sort_reserve - pin_reserve).max(12.0);
    let galley = single_line_galley(ui, job, max_label_w);
    let text_pos = egui::pos2(
        cell_rect.left() + CELL_PADDING_X,
        cell_rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, name_color);
    if is_pinned {
        let pin_x = cell_rect.right() - CELL_PADDING_X - 5.0 - sort_reserve;
        ui.painter().text(
            egui::pos2(pin_x, cell_rect.center().y),
            Align2::CENTER_CENTER,
            icon::PUSH_PIN,
            FontId::proportional(11.0),
            palette.accent,
        );
    }
    if let Some((sort_glyph, sort_color)) = sort_indicator {
        ui.painter().text(
            egui::pos2(cell_rect.right() - CELL_PADDING_X - 5.0, cell_rect.center().y),
            Align2::CENTER_CENTER,
            sort_glyph,
            FontId::proportional(12.5),
            sort_color,
        );
    }
    if active_sort_dir.is_some() {
        ui.painter().hline(
            cell_rect.left()..=cell_rect.right(),
            cell_rect.bottom() - 1.5,
            Stroke::new(2.0, palette.accent),
        );
    }
    if response.clicked() {
        interaction.clicked_header = Some(column_index);
    }
    response.context_menu(|ui| {
        ui.set_min_width(210.0);
        let pin_label = if is_pinned { "Unpin column" } else { "Pin column" };
        if ui
            .add(
                egui::Button::new(icon_text(
                    icon::PUSH_PIN,
                    if is_pinned { palette.warning } else { palette.accent },
                    pin_label,
                    palette.text_primary,
                    13.0,
                ))
                .frame(false),
            )
            .clicked()
        {
            interaction.toggle_pin_column = Some(column_index);
            ui.close_menu();
        }
        if !view.pinned_columns.is_empty()
            && ui
                .add(
                    egui::Button::new(icon_text(
                        icon::X,
                        palette.text_muted,
                        "Unpin all columns",
                        palette.text_primary,
                        13.0,
                    ))
                    .frame(false),
                )
                .clicked()
        {
            interaction.unpin_all_columns = true;
            ui.close_menu();
        }
        ui.separator();
        if view.is_sortable {
            if ui
                .add(
                    egui::Button::new(icon_text(
                        icon::SORT_DESCENDING,
                        palette.accent,
                        "Sort Descending",
                        palette.text_primary,
                        13.0,
                    ))
                    .frame(false),
                )
                .clicked()
            {
                interaction.header_sort_override = Some((column_index, Some(SortDirection::Desc)));
                ui.close_menu();
            }
            if ui
                .add(
                    egui::Button::new(icon_text(
                        icon::SORT_ASCENDING,
                        palette.accent,
                        "Sort Ascending",
                        palette.text_primary,
                        13.0,
                    ))
                    .frame(false),
                )
                .clicked()
            {
                interaction.header_sort_override = Some((column_index, Some(SortDirection::Asc)));
                ui.close_menu();
            }
            if active_sort_dir.is_some()
                && ui
                    .add(
                        egui::Button::new(icon_text(
                            icon::X,
                            palette.text_muted,
                            "Clear Sort",
                            palette.text_primary,
                            13.0,
                        ))
                        .frame(false),
                    )
                    .clicked()
            {
                interaction.header_sort_override = Some((column_index, None));
                ui.close_menu();
            }
            ui.separator();
        }
        if ui
            .add(
                egui::Button::new(icon_text(
                    icon::COLUMNS,
                    palette.text_muted,
                    "Auto-fit all columns",
                    palette.text_primary,
                    13.0,
                ))
                .frame(false),
            )
            .clicked()
        {
            interaction.autofit_all_columns = true;
            ui.close_menu();
        }
        if ui
            .add(
                egui::Button::new(icon_text(
                    icon::ARROW_COUNTER_CLOCKWISE,
                    palette.text_muted,
                    "Reset column widths",
                    palette.text_primary,
                    13.0,
                ))
                .frame(false),
            )
            .clicked()
        {
            interaction.reset_column_widths = true;
            ui.close_menu();
        }
    });
    let pin_note = if is_pinned { " · Pinned" } else { "" };
    let hover_tip = if view.is_sortable {
        match active_sort_dir {
            None => format!("{}{pin_note} · Click to sort descending · Drag right edge to resize", column.type_name),
            Some(SortDirection::Desc) => {
                format!(
                    "{}{pin_note} · Sorted DESC — click for ascending · Drag right edge to resize",
                    column.type_name
                )
            }
            Some(SortDirection::Asc) => {
                format!(
                    "{}{pin_note} · Sorted ASC — click to reset order · Drag right edge to resize",
                    column.type_name
                )
            }
        }
    } else {
        format!("{}{pin_note} · Drag right edge to resize", column.type_name)
    };
    response.on_hover_text(hover_tip);
    resizing_x
}

fn paint_body_row(
    ui: &mut Ui,
    view: &ResultTableView,
    row: usize,
    total_width: f32,
    outbound_fk_by_col: &[bool],
    mut inline_editor: Option<&mut InlineCellEditor>,
) -> Option<TableAction> {
    let palette = view.palette;
    let (row_rect, _) = ui.allocate_exact_size(egui::vec2(total_width, ROW_HEIGHT), Sense::hover());
    let base_clip = ui.clip_rect();
    let layout = compute_row_column_layout(row_rect, base_clip, view.column_widths, view.pinned_columns);
    let is_row_selected = view.row_selection.contains(row);
    let is_row_hovered = ui.rect_contains_pointer(row_rect);
    let row_highlight = if is_row_selected {
        Some(palette.accent_soft)
    } else {
        is_row_hovered.then_some(palette.bg_hover)
    };

    let mut action = None;

    let unpinned_clip = base_clip.intersect(Rect::from_min_max(
        egui::pos2(layout.frozen_right_x, row_rect.top()),
        egui::pos2(base_clip.right(), row_rect.bottom()),
    ));
    if unpinned_clip.width() > 0.5 {
        ui.scope_builder(egui::UiBuilder::new().max_rect(row_rect), |ui| {
            ui.set_clip_rect(unpinned_clip);
            if let Some(highlight) = row_highlight {
                ui.painter().rect_filled(unpinned_clip, 0.0, highlight);
            }
            for &(column_index, cell_rect) in &layout.unpinned {
                if let Some(cell_action) = paint_body_cell(
                    ui,
                    view,
                    row,
                    column_index,
                    cell_rect,
                    unpinned_clip,
                    row_highlight.is_some(),
                    outbound_fk_by_col,
                    inline_editor.as_deref_mut(),
                ) {
                    action = Some(cell_action);
                }
            }
            let stroke = Stroke::new(1.0, palette.divider);
            for &(_, cell_rect) in &layout.unpinned {
                ui.painter().vline(cell_rect.right() - 0.5, row_rect.y_range(), stroke);
            }
        });
    }

    let frozen_rect = Rect::from_min_max(
        egui::pos2(layout.frozen_origin_x, row_rect.top()),
        egui::pos2(layout.frozen_right_x, row_rect.bottom()),
    );
    let frozen_clip = base_clip.intersect(frozen_rect);
    if frozen_clip.width() > 0.5 {
        ui.scope_builder(egui::UiBuilder::new().max_rect(frozen_rect), |ui| {
            ui.set_clip_rect(frozen_clip);
            ui.painter().rect_filled(frozen_rect, 0.0, palette.bg_card);
            if let Some(highlight) = row_highlight {
                ui.painter().rect_filled(frozen_rect, 0.0, highlight);
            }

            let number_rect = Rect::from_min_size(
                egui::pos2(layout.frozen_origin_x, row_rect.top()),
                egui::vec2(ROW_NUMBER_WIDTH, ROW_HEIGHT),
            );
            let number_interact = number_rect.intersect(frozen_clip);
            if number_interact.width() > 0.5 {
                let number_response = ui.interact(number_interact, ui.id().with(("row_number", row)), Sense::click());
                if number_response.clicked() {
                    let mode = RowSelectMode::from_modifiers(ui.input(|input| input.modifiers));
                    action = Some(TableAction::SelectRow { row, mode });
                }
                number_response.context_menu(|ui| {
                    if let Some(menu_action) = render_cell_context_menu(ui, view, row, 0) {
                        action = Some(menu_action);
                    }
                });
            }
            ui.painter().text(
                egui::pos2(layout.frozen_origin_x + ROW_NUMBER_WIDTH - CELL_PADDING_X, row_rect.center().y),
                Align2::RIGHT_CENTER,
                row_badge(view, row),
                FontId::monospace(11.0),
                if is_row_selected {
                    palette.accent
                } else {
                    palette.text_muted
                },
            );

            for &(column_index, cell_rect) in &layout.pinned {
                if let Some(cell_action) = paint_body_cell(
                    ui,
                    view,
                    row,
                    column_index,
                    cell_rect,
                    frozen_clip,
                    row_highlight.is_some(),
                    outbound_fk_by_col,
                    inline_editor.as_deref_mut(),
                ) {
                    action = Some(cell_action);
                }
            }

            let stroke = Stroke::new(1.0, palette.divider);
            ui.painter().vline(
                layout.frozen_origin_x + ROW_NUMBER_WIDTH - 0.5,
                row_rect.y_range(),
                stroke,
            );
            for &(_, cell_rect) in &layout.pinned {
                ui.painter().vline(cell_rect.right() - 0.5, row_rect.y_range(), stroke);
            }
        });
    }

    if !layout.pinned.is_empty() && layout.frozen_right_x <= base_clip.right() {
        ui.painter().vline(
            layout.frozen_right_x - 0.5,
            row_rect.y_range(),
            Stroke::new(1.5, palette.border),
        );
        if layout.offset_x > 1.0 {
            let shadow_rect = Rect::from_min_max(
                egui::pos2(layout.frozen_right_x, row_rect.top()),
                egui::pos2((layout.frozen_right_x + 4.0).min(base_clip.right()), row_rect.bottom()),
            );
            ui.painter()
                .rect_filled(shadow_rect, 0.0, egui::Color32::from_black_alpha(18));
        }
    }
    ui.painter().hline(
        row_rect.x_range(),
        row_rect.bottom() - 0.5,
        Stroke::new(1.0, palette.divider),
    );
    action
}

#[allow(clippy::too_many_arguments)]
fn paint_body_cell(
    ui: &mut Ui,
    view: &ResultTableView,
    row: usize,
    column_index: usize,
    cell_rect: Rect,
    clip_bounds: Rect,
    is_row_highlighted: bool,
    outbound_fk_by_col: &[bool],
    inline_editor: Option<&mut InlineCellEditor>,
) -> Option<TableAction> {
    let palette = view.palette;
    let is_editing_here = inline_editor
        .as_deref()
        .is_some_and(|editor| editor.row == row && editor.column == column_index);
    if is_editing_here {
        if let Some(editor) = inline_editor {
            return render_inline_cell_editor(ui, view, cell_rect, editor);
        }
        return None;
    }

    let has_col_fk = outbound_fk_by_col.get(column_index).copied().unwrap_or(false);
    render_data_cell_with_fk(
        ui,
        view,
        row,
        column_index,
        cell_rect,
        is_row_highlighted,
        has_col_fk,
    );
    let interact_rect = cell_rect.intersect(clip_bounds);
    if interact_rect.width() <= 0.5 {
        return None;
    }
    let mut action = None;
    let response = ui.interact(interact_rect, ui.id().with(("cell", row, column_index)), Sense::click());
    if let Some(cell_action) = cell_response_action(ui, view, &response, row, column_index) {
        action = Some(cell_action);
    }
    if let Some(tooltip) = modified_cell_tooltip(view, row, column_index) {
        response.clone().on_hover_text(tooltip);
    } else if has_col_fk && row < view.page.row_count && view.page.cell_str(row, column_index).is_some() {
        if let Some(fk) = view.outbound_fk_for_column(column_index) {
            response
                .clone()
                .on_hover_text(format!("FK → {}.{} · Cmd+Click to open", fk.ref_table, fk.ref_column));
        }
    } else if row < view.page.row_count {
        if let Some(raw) = view.page.cell_str(row, column_index) {
            if needs_hover_preview(raw) {
                response.clone().on_hover_ui(|ui| {
                    ui.set_max_width(480.0);
                    let preview = format_cell_hover_preview(raw);
                    ui.label(
                        RichText::new(preview)
                            .monospace()
                            .size(11.5)
                            .color(palette.text_primary),
                    );
                });
            }
        }
    }
    response.context_menu(|ui| {
        if let Some(menu_action) = render_cell_context_menu(ui, view, row, column_index) {
            action = Some(menu_action);
        }
    });
    action
}

fn needs_hover_preview(raw: &str) -> bool {
    if raw.len() > HOVER_PREVIEW_MIN_CHARS || raw.contains('\n') {
        return true;
    }
    let trimmed = raw.trim();
    (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
}

fn format_cell_hover_preview(raw: &str) -> String {
    let trimmed = raw.trim();
    let candidate = if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|val| serde_json::to_string_pretty(&val).ok())
            .unwrap_or_else(|| raw.to_string())
    } else {
        raw.to_string()
    };
    let mut chars = candidate.chars();
    let head: String = chars.by_ref().take(HOVER_PREVIEW_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn render_inline_cell_editor(
    ui: &mut Ui,
    view: &ResultTableView,
    cell_rect: Rect,
    editor: &mut InlineCellEditor,
) -> Option<TableAction> {
    let palette = view.palette;
    ui.painter().rect_filled(cell_rect, 0.0, palette.bg_card);
    ui.painter().rect_stroke(
        cell_rect.shrink(0.5),
        0.0,
        Stroke::new(1.5, palette.accent),
        egui::StrokeKind::Inside,
    );

    let was_newly_focused = editor.needs_focus;
    let inner_rect = cell_rect.shrink2(egui::vec2(5.0, 2.0));
    let mut output = ui
        .allocate_new_ui(egui::UiBuilder::new().max_rect(inner_rect), |ui| {
            egui::TextEdit::singleline(&mut editor.buffer)
                .id(egui::Id::new(("inline_cell_editor", view.tab_id, editor.row, editor.column)))
                .font(FontId::monospace(CELL_FONT_SIZE))
                .frame(false)
                .desired_width(f32::INFINITY)
                .show(ui)
        })
        .inner;

    if editor.needs_focus {
        output.response.request_focus();
        if editor.select_all {
            let char_len = editor.buffer.chars().count();
            output.state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(char_len),
            )));
            output.state.store(ui.ctx(), output.response.id);
        }
        editor.needs_focus = false;
        return None;
    }

    if was_newly_focused {
        return None;
    }

    let (esc, shift_enter, enter, tab, shift_tab) = ui.ctx().input_mut(|input| {
        let esc = input.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
        let shift_enter = input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter);
        let enter = input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
        let shift_tab = input.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab);
        let tab = input.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
        (esc, shift_enter, enter, tab, shift_tab)
    });

    if esc {
        return Some(TableAction::CancelInlineEdit);
    }
    if shift_enter {
        return Some(TableAction::PromoteInlineToInspector);
    }
    if enter {
        return Some(TableAction::CommitInlineEdit(InlineCommitMove::Down));
    }
    if shift_tab {
        return Some(TableAction::CommitInlineEdit(InlineCommitMove::Left));
    }
    if tab {
        return Some(TableAction::CommitInlineEdit(InlineCommitMove::Right));
    }
    if output.response.lost_focus() {
        return Some(TableAction::CommitInlineEdit(InlineCommitMove::Stay));
    }
    None
}

fn cell_response_action(
    ui: &Ui,
    view: &ResultTableView,
    response: &egui::Response,
    row: usize,
    column: usize,
) -> Option<TableAction> {
    if response.double_clicked() {
        if view.editability.is_column_editable(column) {
            return Some(TableAction::StartInlineEdit { row, column });
        }
        return Some(TableAction::OpenInspector { row, column });
    }
    if response.clicked() {
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.command && !modifiers.shift && row < view.page.row_count && view.page.cell_str(row, column).is_some()
        {
            if let Some(fk) = view.outbound_fk_for_column(column) {
                return Some(TableAction::NavigateFk {
                    target_schema: fk.ref_schema.clone(),
                    target_table: fk.ref_table.clone(),
                    target_column: fk.ref_column.clone(),
                    row,
                    column,
                });
            }
        }
        let mode = RowSelectMode::from_modifiers(modifiers);
        return Some(TableAction::SelectCell { row, column, mode });
    }
    if response.secondary_clicked() && !view.row_selection.contains(row) {
        return Some(TableAction::SelectCell {
            row,
            column,
            mode: RowSelectMode::Replace,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_row_column_layout_keeps_pinned_columns_fixed_during_horizontal_scroll() {
        let row_rect = Rect::from_min_size(egui::pos2(-120.0, 0.0), egui::vec2(656.0, 30.0));
        let clip = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 30.0));
        let widths = [100.0, 120.0, 180.0, 200.0];
        let pinned = [2];
        let layout = compute_row_column_layout(row_rect, clip, &widths, &pinned);

        assert_eq!(layout.offset_x, 120.0);
        assert_eq!(layout.frozen_origin_x, 0.0);
        assert_eq!(layout.pinned.len(), 1);
        assert_eq!(layout.pinned[0].0, 2);
        assert_eq!(layout.pinned[0].1.left(), ROW_NUMBER_WIDTH);
        assert_eq!(layout.pinned[0].1.width(), 180.0);
        assert_eq!(layout.frozen_right_x, ROW_NUMBER_WIDTH + 180.0);
        // Column 0 (left=-120 + 56 + 180 = 116, right=216) is clipped at frozen_right_x=236 so excluded;
        // Column 1 (left=216, right=336) and Column 3 (left=336, right=536) are visible in unpinned zone!
        let unpinned_indices: Vec<usize> = layout.unpinned.iter().map(|(idx, _)| *idx).collect();
        assert_eq!(unpinned_indices, vec![1, 3]);
    }
}

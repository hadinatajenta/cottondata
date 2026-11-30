use super::completion_popup::{
    collect_where_completions, consume_completion_keys, render_completion_popup, CompletionKeyAction,
};
use super::query_tab::QueryTab;
use super::sql_editor::{byte_to_char_index, char_index_to_byte};
use super::insert_completion;
use crate::theme::Palette;
use crate::ui_kit::{ghost_button, icon};
use cottondata_sql::SchemaTableHint;
use eframe::egui::{
    self,
    text::{CCursor, CCursorRange},
};

pub(super) fn render_where_filter(
    ui: &mut egui::Ui,
    p: Palette,
    tab: &mut QueryTab,
    table_name: Option<&str>,
    is_busy: bool,
) -> bool {
    let where_input_id = egui::Id::new(("table_where_input", tab.id));
    if let Some(pending_byte) = tab.where_pending_cursor_byte.take() {
        let char_idx = byte_to_char_index(&tab.filter_sort.where_clause, pending_byte);
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), where_input_id) {
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(char_idx),
                CCursor::new(char_idx),
            )));
            state.store(ui.ctx(), where_input_id);
        }
    }
    let is_where_focused = ui.memory(|memory| memory.has_focus(where_input_id));
    let hint = if (is_where_focused || tab.where_completion.is_active) && tab.last_load_was_table_page {
        table_name.and_then(|table_name| {
            tab.page.as_ref().map(|page| SchemaTableHint {
                name: table_name.to_string(),
                columns: page
                    .columns
                    .iter()
                    .map(|column| (column.sql_column_name().to_string(), column.type_name.clone()))
                    .collect(),
            })
        })
    } else {
        None
    };
    let mut accepted_where_completion = false;
    if is_where_focused && tab.where_completion.is_active {
        if let Some(hint) = hint.as_ref() {
            let (items, _) =
                collect_where_completions(&tab.filter_sort.where_clause, tab.where_cursor_byte, hint);
            if !items.is_empty() {
                match consume_completion_keys(ui, &mut tab.where_completion, items.len()) {
                    Some(CompletionKeyAction::Accept(idx)) => {
                        if let Some(chosen) = items.get(idx) {
                            let new_cursor = insert_completion(
                                &mut tab.filter_sort.where_clause,
                                tab.where_cursor_byte,
                                &chosen.label,
                            );
                            tab.where_cursor_byte = new_cursor;
                            tab.where_pending_cursor_byte = Some(new_cursor);
                            tab.where_completion.is_active = false;
                            accepted_where_completion = true;
                        }
                    }
                    Some(CompletionKeyAction::Dismiss) => {
                        tab.where_completion.is_active = false;
                    }
                    None => {}
                }
            }
        }
    }
    let filter_output = egui::TextEdit::singleline(&mut tab.filter_sort.where_clause)
        .id(where_input_id)
        .hint_text("status = 'active' AND id > 100")
        .font(egui::TextStyle::Monospace)
        .desired_width(220.0)
        .show(ui);
    let filter_resp = filter_output.response;
    if filter_resp.changed() && !accepted_where_completion {
        tab.where_completion.is_active = true;
        tab.where_completion.selected_idx = 0;
        tab.where_completion.should_scroll_to_selected = true;
        ui.ctx().request_repaint();
    }
    if !filter_resp.has_focus() {
        tab.where_completion.is_active = false;
    }
    let mut where_caret_rect = None;
    if let Some(range) = filter_output.cursor_range {
        tab.where_cursor_byte =
            char_index_to_byte(&tab.filter_sort.where_clause, range.primary.ccursor.index);
        where_caret_rect = Some(
            filter_output
                .galley
                .pos_from_cursor(&range.primary)
                .translate(filter_output.galley_pos.to_vec2()),
        );
    }
    let is_submitted = filter_resp.lost_focus()
        && ui.input(|input| input.key_pressed(egui::Key::Enter))
        && !accepted_where_completion;
    let mut apply = false;
    if (is_submitted && !is_busy) || ghost_button(ui, p, icon::CHECK, "Apply", !is_busy).clicked() {
        tab.where_completion.is_active = false;
        apply = true;
    }
    if filter_resp.has_focus() && tab.where_completion.is_active {
        if let (Some(hint), Some(caret_rect)) = (hint.as_ref(), where_caret_rect) {
            let (items, typed_prefix) =
                collect_where_completions(&tab.filter_sort.where_clause, tab.where_cursor_byte, hint);
            if !items.is_empty() {
                let popup_id = egui::Id::new(("table_where_completion", tab.id));
                let clicked_idx = render_completion_popup(
                    ui.ctx(),
                    p,
                    popup_id,
                    caret_rect,
                    &typed_prefix,
                    &items,
                    &mut tab.where_completion,
                );
                if let Some(idx) = clicked_idx {
                    if let Some(chosen) = items.get(idx) {
                        let new_cursor = insert_completion(
                            &mut tab.filter_sort.where_clause,
                            tab.where_cursor_byte,
                            &chosen.label,
                        );
                        tab.where_cursor_byte = new_cursor;
                        tab.where_pending_cursor_byte = Some(new_cursor);
                        tab.where_completion.is_active = false;
                        ui.memory_mut(|memory| memory.request_focus(where_input_id));
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
    }
    apply
}

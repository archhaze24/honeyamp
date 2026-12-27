//! Native controls for provider playlist rules. Groups are alternatives.
//! Every condition within one group must match.
use super::*;
use crate::api;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Arc;

const FIELDS: [(&str, &str); 6] = [
    ("artist", "app-artist"),
    ("album", "app-album"),
    ("title", "app-track"),
    ("genre", "app-genre-label"),
    ("year", "app-year-label"),
    ("seconds", "key-arg-seconds"),
];

const OPERATORS: [&str; 5] = ["contains", "=", "!=", "<", ">"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Join(usize),
    Field(usize),
    Operator(usize),
    Value(usize),
    Remove(usize),
    Add,
    Group,
    Retry,
}

impl Cell {
    pub(super) fn index(self) -> Option<usize> {
        match self {
            Self::Join(i) | Self::Field(i) | Self::Operator(i) | Self::Value(i) | Self::Remove(i) => Some(i),
            _ => None,
        }
    }

    fn at_row(self, i: usize) -> Self {
        match self {
            Self::Join(_) if i > 0 => Self::Join(i),
            Self::Operator(_) => Self::Operator(i),
            Self::Value(_) => Self::Value(i),
            Self::Remove(_) => Self::Remove(i),
            _ => Self::Field(i),
        }
    }
}

fn adjacent(focus: Focus, rows: usize, up: bool) -> Option<Focus> {
    match focus {
        Focus::Input if !up && rows > 0 => Some(Focus::Rule(Cell::Value(0))),
        Focus::Rule(Cell::Add | Cell::Group) if up && rows > 0 => Some(Focus::Rule(Cell::Value(rows - 1))),
        Focus::Rule(cell) => {
            let i = cell.index()?;
            if up && i == 0 {
                Some(Focus::Input)
            } else if !up && i + 1 >= rows {
                Some(Focus::Rule(Cell::Add))
            } else {
                Some(Focus::Rule(cell.at_row(if up { i - 1 } else { i + 1 })))
            }
        }
        _ => None,
    }
}

fn operators(field: usize) -> std::ops::Range<usize> {
    match FIELDS[field].0 {
        "year" | "seconds" => 1..OPERATORS.len(),
        _ => 0..3,
    }
}

fn list_height(viewport: f32, rows: usize) -> f32 {
    let available = ((viewport - 300.) / ROW).floor() as usize;
    ROW * rows.min(available.clamp(1, MAX_ROWS)) as f32
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Condition {
    field: String,
    operator: String,
    value: String,
}

#[derive(PartialEq, Eq)]
struct Draft {
    library_revision: u64,
    name: String,
    groups: Vec<Vec<Condition>>,
}

impl Draft {
    fn complete(&self) -> bool {
        !self.name.is_empty()
            && !self.name.contains('\0')
            && !self.groups.is_empty()
            && self.groups.iter().all(|group| !group.is_empty() && group.iter().all(|c| !c.value.trim().is_empty()))
    }
}

struct Row {
    starts_group: bool,
    field: usize,
    operator: usize,
    input: Entity<TextInput>,
}

impl Row {
    fn new(
        starts_group: bool,
        field: usize,
        operator: usize,
        value: &str,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(tr("playlist-value"), window, cx));
        input.update(cx, |input, cx| input.set_text(value, window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &TextInputEvent, _, cx| {
            if *event == TextInputEvent::Changed
                && let Some(dialog) = &this.playlists.dialog
                && dialog.rules.as_ref().is_some_and(|rules| rules.rows.iter().any(|r| &r.input == input))
            {
                this.preview_rules(cx);
            }
        })
        .detach();
        Self { starts_group, field, operator, input }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Load,
    Preview,
    Save,
}

pub(super) struct Rules {
    source: api::SourceId,
    rows: Vec<Row>,
    message: String,
    loading: bool,
    saving: bool,
    failed: bool,
    previewed: Option<Draft>,
    // Dropping the UI task alone cannot stop a synchronous worker already running.
    task: Option<(Task<()>, Arc<()>)>,
}

impl Rules {
    pub(super) fn cancel(&mut self) {
        self.task = None;
    }

    pub(super) fn ready(&self, cx: &App) -> bool {
        self.previewed.as_ref().is_some_and(|draft| draft.library_revision == api::library_revision(cx))
            && !self.loading
            && !self.saving
            && api::rule_provider(cx).as_ref() == Some(&self.source)
    }

    fn groups(&self, cx: &App) -> Vec<Vec<Condition>> {
        group_conditions(self.rows.iter().map(|row| {
            let condition = Condition {
                field: FIELDS[row.field].0.to_owned(),
                operator: OPERATORS[row.operator].to_owned(),
                value: row.input.read(cx).text().to_owned(),
            };
            (row.starts_group, condition)
        }))
    }
}

fn group_conditions(rows: impl Iterator<Item = (bool, Condition)>) -> Vec<Vec<Condition>> {
    let mut groups = Vec::new();
    let mut group = Vec::new();
    for (starts_group, condition) in rows {
        if starts_group && !group.is_empty() {
            groups.push(std::mem::take(&mut group));
        }
        group.push(condition);
    }
    if !group.is_empty() {
        groups.push(group);
    }
    groups
}

fn parse_groups(reply: &Value) -> Option<Vec<(bool, usize, usize, String)>> {
    let groups: Vec<Vec<Condition>> = match reply.as_object()?.get("groups") {
        None => Vec::new(),
        Some(groups) => serde_json::from_value(groups.clone()).ok()?,
    };
    let mut rows = vec![];
    for group in groups {
        if group.is_empty() {
            return None;
        }
        for (i, condition) in group.into_iter().enumerate() {
            let field = FIELDS.iter().position(|(id, _)| *id == condition.field)?;
            let operator = OPERATORS.iter().position(|op| *op == condition.operator)?;
            if !operators(field).contains(&operator) || condition.value.contains(['\n', '\r', '\0']) {
                return None;
            }
            rows.push((i == 0, field, operator, condition.value));
        }
    }
    Some(rows)
}

impl Dialog {
    pub(in crate::main_window) fn plugin_input(&self) -> Option<Entity<TextInput>> {
        if self.closing || self.rules.as_ref().is_some_and(|rules| rules.saving || rules.loading) {
            return None;
        }
        self.focused_input().cloned()
    }

    pub(super) fn offer_rules(&self, cx: &App) -> bool {
        self.rules.is_none()
            && matches!(self.kind, Kind::New(ref tracks) if tracks.is_empty())
            && api::rule_provider(cx).is_some()
    }

    pub(super) fn focused_input(&self) -> Option<&Entity<TextInput>> {
        match self.focus {
            Focus::Input => Some(&self.input),
            Focus::Rule(Cell::Value(i)) => Some(&self.rules.as_ref()?.rows.get(i)?.input),
            _ => None,
        }
    }

    pub(super) fn rule_step(&self, backward: bool, cx: &App) -> Focus {
        let mut order = vec![Focus::Input];
        if let Some(rules) = &self.rules {
            for i in 0..rules.rows.len() {
                if i != 0 {
                    order.push(Focus::Rule(Cell::Join(i)));
                }
                order.extend([Cell::Field(i), Cell::Operator(i), Cell::Value(i), Cell::Remove(i)].map(Focus::Rule));
            }
            if !rules.loading {
                order.extend([Focus::Rule(Cell::Add), Focus::Rule(Cell::Group)]);
            }
            if rules.failed {
                order.push(Focus::Rule(Cell::Retry));
            }
        } else {
            order.push(Focus::StartRules);
        }
        order.push(Focus::Cancel);
        if self.ready(cx) {
            order.push(Focus::Confirm);
        }
        let current = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if backward { current + order.len() - 1 } else { current + 1 };
        order[next % order.len()]
    }

    pub(super) fn rule_vertical(&self, up: bool, cx: &App) -> Focus {
        self.rules
            .as_ref()
            .and_then(|r| adjacent(self.focus, r.rows.len(), up))
            .unwrap_or_else(|| self.step(up, false, cx))
    }
}

impl MainWindow {
    pub(in crate::main_window::playlists) fn start_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = api::rule_provider(cx) else { return };
        let Some(dialog) = &mut self.playlists.dialog else { return };
        if dialog.closing || dialog.rules.is_some() {
            return;
        }
        let loading = matches!(dialog.kind, Kind::Rename(_));
        let rows = if loading { vec![] } else { vec![Row::new(true, 0, 0, "", window, cx)] };
        dialog.rules = Some(Rules {
            source,
            rows,
            message: String::new(),
            loading,
            saving: false,
            failed: false,
            previewed: None,
            task: None,
        });
        dialog.motion.layer(1);
        dialog.focus(Focus::Input, window, cx);
        if loading {
            self.request_rules(Operation::Load, cx);
        }
    }

    pub(super) fn edit_rule(&mut self, cell: Cell, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        let Some(rules) = &mut dialog.rules else { return };
        if dialog.closing || rules.saving || cell.index().is_some_and(|i| i >= rules.rows.len()) {
            return;
        }
        if rules.loading && cell != Cell::Retry {
            return;
        }
        let mut focus = Focus::Rule(cell);
        match cell {
            Cell::Retry => {
                if !rules.failed {
                    return;
                }
                // A failed save may have reached the provider. Require another
                // preview and explicit confirmation instead of replaying the write.
                let operation = if rules.loading { Operation::Load } else { Operation::Preview };
                dialog.focus(Focus::Input, window, cx);
                return self.request_rules(operation, cx);
            }
            Cell::Join(i) => {
                if i == 0 {
                    return;
                }
                rules.rows[i].starts_group = !rules.rows[i].starts_group;
            }
            Cell::Field(i) => {
                let row = &mut rules.rows[i];
                row.field = (row.field + 1) % FIELDS.len();
                let choices = operators(row.field);
                if !choices.contains(&row.operator) {
                    row.operator = choices.start;
                }
            }
            Cell::Operator(i) => {
                let row = &mut rules.rows[i];
                let choices = operators(row.field);
                row.operator = if choices.contains(&(row.operator + 1)) { row.operator + 1 } else { choices.start };
            }
            Cell::Value(_) => {
                dialog.focus(focus, window, cx);
                return;
            }
            Cell::Remove(i) => {
                let removed = rules.rows.remove(i);
                if removed.starts_group
                    && let Some(next) = rules.rows.get_mut(i)
                {
                    next.starts_group = true;
                }
                focus = Focus::Rule(if rules.rows.is_empty() {
                    Cell::Add
                } else {
                    Cell::Field(i.min(rules.rows.len() - 1))
                });
            }
            Cell::Add | Cell::Group => {
                let i = rules.rows.len();
                rules.rows.push(Row::new(i == 0 || cell == Cell::Group, 0, 0, "", window, cx));
                focus = Focus::Rule(Cell::Value(i));
            }
        }
        dialog.focus(focus, window, cx);
        self.preview_rules(cx);
    }

    pub(super) fn preview_rules(&mut self, cx: &mut Context<Self>) {
        self.request_rules(Operation::Preview, cx);
    }

    pub(crate) fn refresh_rule_preview(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.playlists.dialog else { return };
        let Some(rules) = &dialog.rules else { return };
        if rules.loading {
            self.request_rules(Operation::Load, cx);
        } else {
            self.preview_rules(cx);
        }
    }

    pub(super) fn request_rules(&mut self, op: Operation, cx: &mut Context<Self>) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        let Some(rules) = &mut dialog.rules else { return };
        if dialog.closing || rules.saving || (rules.loading && op != Operation::Load) {
            return;
        }
        rules.cancel();
        rules.failed = false;
        let previewed = rules.previewed.take();
        rules.message.clear();
        cx.notify();
        let draft = Draft {
            library_revision: api::library_revision(cx),
            name: dialog.input.read(cx).text().trim().to_owned(),
            groups: rules.groups(cx),
        };
        if op != Operation::Load && !draft.complete() {
            return;
        }
        // A text field can change before its Changed event reaches the dialog.
        // Never submit values that differ from the last successful preview.
        if op == Operation::Save && previewed.as_ref() != Some(&draft) {
            return self.preview_rules(cx);
        }
        let list = match &dialog.kind {
            Kind::Rename(list) => Some(list),
            _ => None,
        };
        let method = match op {
            Operation::Load => "load",
            Operation::Preview => "preview",
            Operation::Save => "save",
        };
        let request = json!({
            "op": method,
            "playlist_id": list.map(|l| l.id),
            "revision": list.map(|l| l.revision),
            "name": draft.name,
            "groups": draft.groups,
        });
        let source = rules.source.clone();
        if api::rule_provider(cx).as_ref() != Some(&source) {
            rules.message = tr("playlist-rules-unavailable").to_owned();
            rules.failed = true;
            return;
        }
        let lifetime = Arc::new(());
        let job = api::rule_job(source.clone(), request, Some(Arc::downgrade(&lifetime)), cx);
        rules.saving = op == Operation::Save;
        rules.message = "…".into();
        let handle = self.window_handle;
        let input = dialog.input.clone();
        let task = cx.spawn(async move |this, cx| {
            if op == Operation::Preview {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            }
            let result = cx.background_spawn(async move { job() }).await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let Some(dialog) = &this.playlists.dialog else { return };
                    if dialog.closing || dialog.input != input {
                        return;
                    }
                    let result = if api::rule_provider(cx).as_ref() == Some(&source) {
                        result
                    } else {
                        Err(tr("playlist-rules-unavailable").to_owned())
                    };
                    this.finish_rules(op, draft, result, window, cx);
                });
            });
        });
        rules.task = Some((task, lifetime));
    }

    fn finish_rules(
        &mut self,
        op: Operation,
        draft: Draft,
        result: Result<Value, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &mut self.playlists.dialog else { return };
        let Some(rules) = &mut dialog.rules else { return };
        rules.saving = false;
        if op != Operation::Save && draft.library_revision != api::library_revision(cx) {
            return self.refresh_rule_preview(cx);
        }
        rules.failed = true;
        rules.message = tr("playlist-rules-unavailable").to_owned();
        cx.notify();
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => {
                rules.message = error.chars().filter(|c| !c.is_control()).take(200).collect();
                return;
            }
        };
        match op {
            Operation::Load => {
                let Some(rows) = parse_groups(&reply) else { return };
                rules.loading = false;
                for (start, field, operator, value) in rows {
                    rules.rows.push(Row::new(start, field, operator, &value, window, cx));
                }
                if rules.rows.is_empty() {
                    rules.rows.push(Row::new(true, 0, 0, "", window, cx));
                }
                self.preview_rules(cx);
            }
            Operation::Preview => {
                let Some(message) = reply["message"].as_str().filter(|s| !s.trim().is_empty()) else { return };
                rules.message = message.chars().filter(|c| !c.is_control()).take(200).collect();
                rules.failed = false;
                rules.previewed = Some(draft);
            }
            Operation::Save => {
                let Some(id) = reply["id"].as_i64().filter(|id| *id > 0) else { return };
                dialog.close(cx);
                self.show_playlist(id, super::super::Landing::Open, window, cx);
            }
        }
    }
}

impl Dialog {
    pub(super) fn rule_panel(
        &self,
        rules: &Rules,
        palette: Palette,
        viewport: Size<Pixels>,
        cx: &mut Context<MainWindow>,
    ) -> Div {
        let count = rules.rows.len();
        let height = list_height(f32::from(viewport.height), count);
        let mut panel = div().flex().flex_col().gap(px(8.0));
        if count > 0 {
            panel = panel.child(
                uniform_list(
                    "playlist-rules-list",
                    count,
                    cx.processor(move |this, range: Range<usize>, _, cx| {
                        let Some(dialog) = &this.playlists.dialog else { return Vec::new() };
                        let Some(rules) = &dialog.rules else { return Vec::new() };
                        range
                            .filter_map(|index| {
                                let row = rules.rows.get(index)?;
                                Some(dialog.rule_row(index, row, palette, cx))
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .w_full()
                .h(px(height)),
            );
        }
        if !rules.loading {
            panel = panel.child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(self.rule_button(Cell::Add, tr("playlist-add-rule"), palette, cx))
                    .child(self.rule_button(Cell::Group, tr("playlist-add-group"), palette, cx)),
            );
        }
        panel.child(
            div()
                .flex()
                .gap(px(8.))
                .items_center()
                .w_full()
                .child(div().min_w_0().flex_1().truncate().child(if rules.failed {
                    rules.message.clone()
                } else {
                    format!("{}  {}", tr("playlist-preview"), rules.message)
                }))
                .when(rules.failed, |row| row.child(self.rule_button(Cell::Retry, tr("playlist-retry"), palette, cx))),
        )
    }

    fn rule_row(&self, i: usize, row: &Row, palette: Palette, cx: &mut Context<MainWindow>) -> Div {
        let join = if i == 0 {
            ""
        } else if row.starts_group {
            tr("playlist-or")
        } else {
            tr("playlist-and")
        };
        let operator = if row.operator == 0 { tr("playlist-contains") } else { OPERATORS[row.operator] };
        let focus = Focus::Rule(Cell::Value(i));
        div()
            .flex()
            .items_center()
            .w_full()
            .h(px(ROW))
            .gap(px(6.0))
            .when(i == 0, |row| row.child(div().w(px(58.)).flex_none()))
            .when(i > 0, |row| row.child(self.rule_button(Cell::Join(i), join, palette, cx).w(px(58.)).flex_none()))
            .child(self.rule_button(Cell::Field(i), tr(FIELDS[row.field].1), palette, cx).w(px(108.)).flex_none())
            .child(self.rule_button(Cell::Operator(i), operator, palette, cx).w(px(114.)).flex_none())
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(palette.line)
                    .bg(white(0.055))
                    .when(self.focus == focus, |field| field.child(self.motion.marker()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.playlist_dialog_action(focus, window, cx);
                        }),
                    )
                    .child(row.input.clone()),
            )
            .child(self.rule_button(Cell::Remove(i), "×", palette, cx))
    }

    fn rule_button(
        &self,
        cell: Cell,
        label: &'static str,
        palette: Palette,
        cx: &mut Context<MainWindow>,
    ) -> Stateful<Div> {
        let focus = Focus::Rule(cell);
        let key = match cell {
            Cell::Join(_) => "rule-join",
            Cell::Field(_) => "rule-field",
            Cell::Operator(_) => "rule-operator",
            Cell::Value(_) => "rule-value",
            Cell::Remove(_) => "rule-remove",
            Cell::Add => "rule-add",
            Cell::Group => "rule-group",
            Cell::Retry => "rule-retry",
        };
        div()
            .id((key, cell.index().unwrap_or_default()))
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .h(px(32.))
            .px(px(9.))
            .rounded(px(7.))
            .bg(white(0.08))
            .hover(move |button| button.bg(palette.accent_wash(0.2)))
            .when(self.focus == focus, |button| button.child(self.motion.marker()))
            .child(div().truncate().child(label))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.playlist_dialog_action(focus, window, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Cell, Condition, Draft, Focus, ROW, adjacent, group_conditions, json, list_height, operators, parse_groups,
    };

    #[test]
    fn vertical_navigation_keeps_the_column_across_groups_and_reaches_the_footer() {
        let value = |i| Focus::Rule(Cell::Value(i));
        let mut focus = Focus::Input;
        for i in 0..15 {
            focus = adjacent(focus, 15, false).unwrap();
            assert_eq!(focus, value(i));
        }
        let add = adjacent(focus, 15, false).unwrap();
        assert_eq!(add, Focus::Rule(Cell::Add));
        assert_eq!(adjacent(add, 15, true), Some(value(14)));
        assert_eq!(adjacent(value(0), 15, true), Some(Focus::Input));
        assert_eq!(adjacent(Focus::Rule(Cell::Join(1)), 15, true), Some(Focus::Rule(Cell::Field(0))));
        assert_eq!(adjacent(Focus::Input, 0, false), None);
    }

    #[test]
    fn viewport_fits_whole_rows_even_at_minimum_window_size() {
        assert_eq!(list_height(420., 20), ROW * 3.);
        assert_eq!(list_height(720., 20), ROW * 8.);
        assert_eq!(list_height(720., 1), ROW);
        assert_eq!(list_height(720., 0), 0.);
    }

    #[test]
    fn comparisons_follow_the_field_type() {
        assert_eq!(operators(0), 0..3);
        assert_eq!(operators(3), 0..3);
        assert_eq!(operators(4), 1..5);
        assert_eq!(operators(5), 1..5);
    }

    #[test]
    fn only_a_complete_unchanged_draft_matches_the_preview() {
        let draft = |name: &str, value: &str| Draft {
            library_revision: 1,
            name: name.into(),
            groups: vec![vec![Condition { field: "artist".into(), operator: "=".into(), value: value.into() }]],
        };
        assert!(!draft("", "One").complete());
        assert!(!draft("Mix", " ").complete());
        let preview = draft("Mix", "One");
        assert!(preview.complete());
        assert!(preview != draft("Mix", "Two"));
        assert!(preview != draft("New", "One"));
        assert!(preview != Draft { library_revision: 2, ..draft("Mix", "One") });
    }

    #[test]
    fn a_join_change_splits_or_merges_groups_without_changing_text() {
        let grouped = |split| {
            group_conditions([true, false, split, false].into_iter().enumerate().map(|(i, starts)| {
                (starts, Condition { field: "title".into(), operator: "=".into(), value: i.to_string() })
            }))
        };
        let groups = grouped(true);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 2);
        assert_eq!(groups[1].len(), 2);
        assert_eq!(grouped(false), vec![groups.into_iter().flatten().collect::<Vec<_>>()]);
    }

    #[test]
    fn groups_keep_literal_values_and_group_boundaries() {
        let reply = json!({"groups":[
            [{"field":"artist","operator":"contains","value":"A & B | C"},
             {"field":"year","operator":">","value":"2000"}],
            [{"field":"title","operator":"=","value":"One"}]
        ]});
        let rows = parse_groups(&reply).unwrap();
        assert_eq!(rows, [(true, 0, 0, "A & B | C".into()), (false, 4, 4, "2000".into()), (true, 2, 1, "One".into()),]);
    }

    #[test]
    fn unsupported_rules_cannot_be_silently_removed() {
        for bad in [
            json!({"groups":[[]]}),
            json!({"groups":[[{"field":"unknown","operator":"=","value":"X"}]]}),
            json!({"groups":[[{"field":"album","operator":"unknown","value":"X"}]]}),
            json!({"groups":[[{"field":"year","operator":"contains","value":"2008"}]]}),
            json!({"groups":[[{"field":"artist","operator":"=","value":"X","negate":true}]]}),
        ] {
            assert!(parse_groups(&bad).is_none());
        }
    }
}

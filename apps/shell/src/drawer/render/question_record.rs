// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::selection::SelectionRenderCtx;

const GAP: f32 = 8.;

/// Where a turn's settled requests are drawn.
pub(super) struct RecordPlace<'a, 'sel> {
    pub(super) controller: &'a AgentRenderSnapshot,
    pub(super) turn_state: &'a agent::TurnState,
    pub(super) scroll: &'a ScrollHandle,
    pub(super) sel: &'a SelectionRenderCtx<'sel>,
    pub(super) focus_composer: bool,
    /// Whether a subagent's question says whose it is, as it does outside the subagent's own pane.
    pub(super) names_subagent: bool,
    pub(super) palette: Palette,
}

/// A turn's settled requests in the order they were asked, with the
/// answered questions that follow one another kept as one group.
#[derive(Default)]
pub(super) struct Settled {
    rows: Vec<AnyElement>,
    records: Vec<Div>,
}

impl Settled {
    pub(super) fn push(&mut self, row: impl IntoElement) {
        self.close_group();
        self.rows.push(row.into_any_element());
    }

    pub(super) fn record(&mut self, record: Div) {
        self.records.push(record);
    }

    pub(super) fn finish(mut self) -> Vec<AnyElement> {
        self.close_group();
        self.rows
    }

    fn close_group(&mut self) {
        if self.records.is_empty() {
            return;
        }
        let group = div().w_full().min_w_0().flex().flex_col().gap(px(GAP));
        self.rows
            .push(group.children(std::mem::take(&mut self.records)).into_any_element());
    }
}

fn source(request: &agent::Request, subagent_title: Option<&str>) -> Option<String> {
    request.subagent.as_ref()?;
    Some(match subagent_title.map(str::trim).filter(|title| !title.is_empty()) {
        Some(title) => format!("Subagent · {title}"),
        None => "Subagent".into(),
    })
}

fn title(request: &agent::Request) -> Option<&str> {
    let title = request.title.trim();
    let repeats = title.eq_ignore_ascii_case("question")
        || request
            .questions
            .first()
            .is_some_and(|q| q.header.as_deref() == Some(title) || q.prompt.trim() == title);
    (!title.is_empty() && !repeats).then_some(title)
}

fn quiet(p: Palette) -> Div {
    div()
        .w_full()
        .min_w_0()
        .text_size(p.interface.px(style::SMALL))
        .line_height(p.interface.line(18.))
        .text_color(rgb(p.muted))
}

struct Words<'a, 'sel> {
    whole: bool,
    long: bool,
    sel: &'a SelectionRenderCtx<'sel>,
}

impl Words<'_, '_> {
    fn shown(&mut self, scope: &str, text: &str) -> AnyElement {
        let text = text.trim().replace("\r\n", "\n");
        let first = agent::format_act_detail(&text);
        self.long |= first != text;
        let shown = if self.whole { text } else { first };
        self.sel.selectable_plain(scope, shown, "\n")
    }

    fn outcome(&mut self, scope: &str, outcome: &agent::QuestionOutcome, p: Palette) -> Div {
        div()
            .w_full()
            .min_w_0()
            .text_size(p.interface.px(style::UI))
            .line_height(p.interface.line(19.))
            .text_color(rgb(if outcome.answered() { p.text } else { p.muted }))
            .child(self.shown(scope, &outcome.text()))
    }
}

impl AgentSurface {
    /// A settled question as a quiet record of each question with its
    /// answer, or `None` for a request that is drawn as a card.
    pub(super) fn question_record(
        &self,
        request: &agent::Request,
        subagent_title: Option<&str>,
        place: &RecordPlace<'_, '_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let record = request.question_record(&agent::request_view(place.turn_state, request))?;
        let source = source(request, subagent_title).filter(|_| place.names_subagent);
        let p = place.palette;
        let mut words = Words {
            whole: place.controller.whole_requests.contains(&request.id),
            long: false,
            sel: place.sel,
        };
        let (pane, scope) = if place.names_subagent {
            ("thread", "answered-question")
        } else {
            ("pane", "answered-question:pane")
        };
        let name = |part: &str| format!("{scope}:{}:{part}", request.id);
        let mut col = div()
            .w_full()
            .min_w_0()
            .pl(px(10.))
            .border_l_2()
            .border_color(rgb(p.line))
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(source.map(|source| {
                quiet(p)
                    .id(SharedString::from(name("source")))
                    .role(Role::Label)
                    .aria_label(source.clone())
                    .font_weight(FontWeight::SEMIBOLD)
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(source)
            }))
            .children(title(request).map(|title| {
                quiet(p)
                    .id(SharedString::from(name("title")))
                    .role(Role::Label)
                    .aria_label(title.to_owned())
                    .child(words.shown(&name("title"), title))
            }));
        for (index, question) in record.questions.iter().enumerate() {
            let scope = name(&index.to_string());
            col = col.child(
                div()
                    .id(SharedString::from(scope.clone()))
                    .role(Role::Label)
                    .aria_label(question.spoken())
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(quiet(p).child(words.shown(&scope, &question.prompt)))
                    .children(
                        question
                            .outcome
                            .as_ref()
                            .map(|outcome| words.outcome(&scope, outcome, p)),
                    ),
            );
        }
        if let (Some(kept), Some(spoken)) = (&record.kept, record.kept_spoken()) {
            let scope = name("kept");
            col = col.child(
                words
                    .outcome(&scope, kept, p)
                    .id(SharedString::from(scope.clone()))
                    .role(Role::Label)
                    .aria_label(spoken),
            );
        }
        if words.long {
            let toggle = (
                words.whole,
                ThreadAction::RequestWhole(request.id.clone()),
                place.focus_composer,
            );
            col = col.child(
                div()
                    .flex()
                    .child(window.with_id(pane, |window| self.whole_toggle(toggle, place.scroll, p, window, cx))),
            );
        }
        Some(col)
    }
}

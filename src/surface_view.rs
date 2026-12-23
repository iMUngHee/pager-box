//! Draws an A2UI surface with this app's own components.

use std::collections::HashMap;
use std::sync::Arc;

use a2ui_runtime::{NodeId, Prop};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::media;
use crate::surface::{self, Answer, Surface};

const PICTURE_HEIGHT: Pixels = px(260.);
/// Bounds the memory one message's pictures take.
const MAX_PICTURES: usize = 8;

/// The person pressed a button.
pub struct Answered(pub Answer);

impl EventEmitter<Answered> for SurfaceView {}

#[derive(Clone)]
enum Field {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

#[derive(Clone)]
enum Picture {
    Loading,
    Ready(Arc<RenderImage>),
    Refused(SharedString),
}

pub struct SurfaceView {
    surface: Surface,
    /// Whether the sender is on this machine, so its file paths are ours.
    local: bool,
    fields: HashMap<NodeId, (Field, Subscription)>,
    open_tabs: HashMap<NodeId, usize>,
    pictures: HashMap<String, Picture>,
    /// The URL of the picture the person asked to see large.
    enlarged: Option<String>,
    problem: Option<SharedString>,
    disabled: bool,
}

impl SurfaceView {
    pub fn new(surface: Surface, local: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            surface,
            local,
            fields: HashMap::new(),
            open_tabs: HashMap::new(),
            pictures: HashMap::new(),
            enlarged: None,
            problem: None,
            disabled: false,
        };
        this.sync(window, cx);
        cx.on_release(|this, cx| {
            for picture in this.pictures.values() {
                if let Picture::Ready(image) = picture {
                    cx.drop_image(image.clone(), None);
                }
            }
        })
        .detach();
        this
    }

    /// Stops or allows pressing the surface's buttons.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    /// Brings the text fields and pictures in line with the surface.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut inputs = Vec::new();
        let mut urls = Vec::new();
        for node in self.surface.nodes() {
            match surface::kind(node) {
                Some("TextField") => {
                    let held = surface::value(node, "value");
                    let held = match held {
                        Some(Value::String(text)) => text.clone(),
                        Some(Value::Number(number)) => number.to_string(),
                        _ => String::new(),
                    };
                    inputs.push((
                        node.id,
                        held,
                        surface::text(node, "variant").to_owned(),
                        surface::text(node, "placeholder").to_owned(),
                    ));
                }
                Some("Image") => urls.push(surface::text(node, "url").to_owned()),
                _ => {}
            }
        }

        self.fields
            .retain(|id, _| inputs.iter().any(|(kept, ..)| kept == id));
        for (id, held, variant, placeholder) in inputs {
            match self.fields.get(&id).map(|(field, _)| field.clone()) {
                None => {
                    let field = self.new_field(id, held, &variant, placeholder, window, cx);
                    self.fields.insert(id, field);
                }
                // Setting an unchanged value would end a Hangul composition.
                Some(field) if field.value(cx) != held => field.set_value(held, window, cx),
                Some(_) => {}
            }
        }
        self.load_pictures(urls, cx);
        cx.notify();
    }

    fn new_field(
        &self,
        id: NodeId,
        held: String,
        variant: &str,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Field, Subscription) {
        if variant == "longText" {
            let state = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .placeholder(placeholder)
                    .default_value(held)
            });
            let events = cx.subscribe_in(&state, window, move |this, state, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = state.read(cx).value();
                    this.enter(id, json!(text.as_ref()), window, cx);
                }
            });
            (Field::Lines(state), events)
        } else {
            let masked = variant == "obscured";
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder)
                    .default_value(held)
            });
            let events = cx.subscribe_in(&state, window, move |this, state, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = state.read(cx).value();
                    this.enter(id, json!(text.as_ref()), window, cx);
                }
            });
            (Field::Line(state), events)
        }
    }

    /// Loads the pictures not seen before, one at a time: decoding one can
    /// take many times the memory it keeps.
    fn load_pictures(&mut self, urls: Vec<String>, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        for url in urls {
            if self.pictures.contains_key(&url) {
                continue;
            }
            let picture = if self.pictures.len() < MAX_PICTURES {
                wanted.push(url.clone());
                Picture::Loading
            } else {
                Picture::Refused("사진이 너무 많아 열지 않았습니다".into())
            };
            self.pictures.insert(url, picture);
        }
        let local = self.local;
        cx.spawn(async move |this, cx| {
            for url in wanted {
                let asked = url.clone();
                let loaded = cx
                    .background_executor()
                    .spawn(async move { media::load(&asked, local) })
                    .await;
                let picture = match loaded {
                    Ok(image) => Picture::Ready(image),
                    Err(error) => Picture::Refused(error.to_string().into()),
                };
                let shown = this.update(cx, |this, cx| {
                    this.pictures.insert(url, picture);
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The picture the person asked to see large.
    pub fn enlarged(&self) -> Option<Arc<RenderImage>> {
        match self.pictures.get(self.enlarged.as_ref()?)? {
            Picture::Ready(image) => Some(image.clone()),
            _ => None,
        }
    }

    pub fn close_enlarged(&mut self, cx: &mut Context<Self>) {
        self.enlarged = None;
        cx.notify();
    }

    fn enter(&mut self, node: NodeId, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = self
            .surface
            .enter(node, value)
            .err()
            .map(|error| format!("입력을 저장하지 못했습니다: {error:#}").into());
        self.sync(window, cx);
    }

    fn press(&mut self, node: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        // A second click can arrive before the disabled button is drawn.
        if self.disabled {
            return;
        }
        match self.surface.press(node) {
            Ok(answer) => {
                self.problem = None;
                cx.emit(Answered(answer));
            }
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        self.sync(window, cx);
    }

    fn children(&self, prop: Option<&Prop>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match prop {
            Some(Prop::Node(id)) => vec![self.draw(*id, cx)],
            Some(Prop::Nodes(ids)) => ids.iter().map(|id| self.draw(*id, cx)).collect(),
            _ => Vec::new(),
        }
    }

    fn draw(&self, id: NodeId, cx: &mut Context<Self>) -> AnyElement {
        let Some(node) = self.surface.node(id) else {
            return Empty.into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let name = |part: &str| -> SharedString { format!("{}:{part}", node.instance_id).into() };
        let content = match surface::kind(node) {
            Some("Text") => {
                let text = div().child(surface::text(node, "text").to_owned());
                match surface::text(node, "variant") {
                    "caption" => text.text_sm().text_color(muted),
                    _ => text,
                }
            }
            Some("Column") => div()
                .flex()
                .flex_col()
                .gap_3()
                .children(self.children(node.prop("children"), cx)),
            Some("Row") => div()
                .flex()
                .gap_3()
                .children(self.children(node.prop("children"), cx)),
            Some("Card") => div()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .children(self.children(node.prop("child"), cx)),
            Some("Divider") => div().h(px(1.)).w_full().bg(cx.theme().border),
            Some("Tabs") => {
                let tabs = surface::entries(node, "tabs");
                let open = self.open_tabs.get(&id).copied().unwrap_or(0);
                let open = open.min(tabs.len().saturating_sub(1));
                let titles = tabs
                    .iter()
                    .map(|tab| Tab::new().label(surface::field_text(tab, "title").to_owned()));
                let bar = TabBar::new(name("tabs"))
                    .underline()
                    .selected_index(open)
                    .children(titles)
                    .on_click(cx.listener(move |this, index: &usize, _, cx| {
                        this.open_tabs.insert(id, *index);
                        cx.notify();
                    }));
                let child = tabs.get(open).and_then(|tab| surface::field(tab, "child"));
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(bar)
                    .children(self.children(child, cx))
            }
            Some("Image") => self.draw_picture(
                name("image"),
                surface::text(node, "url").to_owned(),
                surface::text(node, "description").to_owned(),
                cx,
            ),
            Some("ChoicePicker") => {
                let chosen = surface::selected(node);
                let many = surface::text(node, "variant") == "multipleSelection";
                let options: Vec<AnyElement> = surface::entries(node, "options")
                    .into_iter()
                    .map(|option| {
                        let value = surface::field_text(option, "value").to_owned();
                        let label = surface::field_text(option, "label").to_owned();
                        let on = chosen.contains(&value.as_str());
                        let key = name(&value);
                        let choose = cx.listener(move |this: &mut Self, _: &bool, window, cx| {
                            if let Some(node) = this.surface.node(id) {
                                let next = surface::after_choosing(node, &value);
                                this.enter(id, next, window, cx);
                            }
                        });
                        if many {
                            let option = Checkbox::new(key).label(label).checked(on);
                            option.on_click(choose).into_any_element()
                        } else {
                            let option = Radio::new(key).label(label).checked(on);
                            option.on_click(choose).into_any_element()
                        }
                    })
                    .collect();
                labelled(surface::text(node, "label"), options)
            }
            Some("CheckBox") => {
                let on = surface::value(node, "value") == Some(&Value::Bool(true));
                let label = surface::text(node, "label").to_owned();
                div().child(
                    Checkbox::new(name("check"))
                        .label(label)
                        .checked(on)
                        .on_click(cx.listener(move |this, on: &bool, window, cx| {
                            this.enter(id, json!(on), window, cx);
                        })),
                )
            }
            Some("TextField") => {
                let label = surface::text(node, "label");
                let input = self.fields.get(&id).map(|(field, _)| match field {
                    Field::Line(state) => Input::new(state)
                        .aria_label(label.to_owned())
                        .into_any_element(),
                    Field::Lines(state) => Textarea::new(state)
                        .aria_label(label.to_owned())
                        .into_any_element(),
                });
                labelled(label, input)
            }
            Some("Button") => {
                let button = Button::new(name("button"))
                    .disabled(self.disabled || surface::is_blocked(node))
                    .on_click(cx.listener(move |this, _, window, cx| this.press(id, window, cx)));
                let button = match surface::text(node, "variant") {
                    "primary" => button.primary(),
                    "borderless" => button.ghost(),
                    _ => button.outline(),
                };
                // The label is the text of the child, so a click on it reaches the button.
                let label = match node.prop("child") {
                    Some(Prop::Node(child)) => self
                        .surface
                        .node(*child)
                        .map(|child| surface::text(child, "text").to_owned())
                        .filter(|text| !text.is_empty()),
                    _ => None,
                };
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button.label(label.unwrap_or_else(|| "보내기".into())))
            }
            other => div().text_sm().text_color(muted).child(match other {
                Some(kind) => format!("아직 그리지 못하는 부품: {kind}"),
                None => format!("알 수 없는 부품: {}", node.component_id),
            }),
        };

        let failed = node.validation.iter().flat_map(|checks| &checks.errors);
        let failed = failed.map(|message| div().text_sm().text_color(muted).child(message.clone()));
        let content = content.children(failed);
        match surface::value(node, "weight").and_then(Value::as_f64) {
            Some(weight) if weight > 0. => content
                .flex_grow(weight as f32)
                .flex_shrink_1()
                .flex_basis(relative(0.))
                .min_w_0()
                .into_any_element(),
            _ => content.min_w_0().into_any_element(),
        }
    }

    fn draw_picture(
        &self,
        id: SharedString,
        url: String,
        description: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let frame = div()
            .h(PICTURE_HEIGHT)
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .text_sm()
            .text_color(muted);
        match self.pictures.get(&url) {
            Some(Picture::Ready(image)) => frame.child(
                div()
                    .id(id)
                    .size_full()
                    .cursor_pointer()
                    .role(accesskit::Role::Button)
                    .aria_label(format!("{description} 크게 보기"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.enlarged = Some(url.clone());
                        cx.notify();
                    }))
                    .child(picture(image)),
            ),
            Some(Picture::Refused(reason)) => {
                frame.child(div().p_3().child(format!("{description}: {reason}")))
            }
            Some(Picture::Loading) | None => frame.child("사진을 여는 중"),
        }
    }
}

pub fn picture(image: &Arc<RenderImage>) -> Img {
    img(image.clone())
        .size_full()
        .object_fit(ObjectFit::Contain)
}

fn labelled(label: &str, content: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .child(label.to_owned()),
        )
        .children(content)
}

impl Field {
    fn value(&self, cx: &App) -> SharedString {
        match self {
            Field::Line(state) => state.read(cx).value(),
            Field::Lines(state) => state.read(cx).value(),
        }
    }

    #[cfg(test)]
    fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Field::Line(state) => state.update(cx, |state, cx| state.focus(window, cx)),
            Field::Lines(state) => state.update(cx, |state, cx| state.focus(window, cx)),
        }
    }

    fn set_value(&self, value: String, window: &mut Window, cx: &mut App) {
        match self {
            Field::Line(state) => state.update(cx, |state, cx| state.set_value(value, window, cx)),
            Field::Lines(state) => state.update(cx, |state, cx| state.set_value(value, window, cx)),
        }
    }
}

impl Render for SurfaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.surface.root().map(|root| self.draw(root, cx));
        let problem = self.problem.clone().map(|problem| {
            div()
                .mt_2()
                .text_sm()
                .text_color(cx.theme().danger)
                .child(problem)
        });
        div().children(root).children(problem)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: it would bring in GPUI's `test`, shadowing the built-in one.
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;

    use super::{Answered, Picture, SurfaceView};
    use crate::surface::Surface;
    use crate::surface::tests::{COMPARE, find};

    #[gpui_kit::test]
    fn choosing_typing_and_pressing_make_one_answer(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(Surface::parse(COMPARE).unwrap(), true, window, cx)
        });
        let answers = Rc::new(RefCell::new(Vec::new()));
        let heard = answers.clone();
        let _answers = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, Answered(body), _| {
                heard.borrow_mut().push(body.body.clone());
            })
        });

        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("send:button", cx);
        });
        assert!(answers.borrow().is_empty(), "nothing is chosen yet");

        cx.update(|window, cx| {
            window.click("pick:b", cx);
            window.render_frame(cx);
        });
        let field = view.read_with(cx, |view, _| {
            view.fields[&find(&view.surface, "note")].0.clone()
        });
        cx.update(|window, cx| {
            field.focus(window, cx);
            window.input("여백이 좋아요", cx);
            window.render_frame(cx);
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("send:button", cx);
        });
        let answers = answers.borrow();
        assert_eq!(answers.len(), 1);
        assert!(
            answers[0].starts_with("시안 b 선택. 메모: 여백이 좋아요\n"),
            "{}",
            answers[0]
        );
    }

    #[gpui_kit::test]
    fn a_picture_from_another_machine_says_why_it_is_missing(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(Surface::parse(COMPARE).unwrap(), false, window, cx)
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.pictures.len(), 2);
            for picture in view.pictures.values() {
                assert!(
                    matches!(picture, Picture::Refused(reason) if reason.contains("다른 기기"))
                );
            }
        });
    }
}

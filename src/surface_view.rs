//! Draws an A2UI surface with this app's own components.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use a2ui_runtime::{Node, NodeId, Prop};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::Radio;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::reveal::{bring_into_view, reveal};
use crate::rich_text::{is_web, open_link, rich_text};
use crate::surface::{self, Choice, Surface};
use crate::{media, theme};

const PICTURE_HEIGHT: Pixels = px(260.);
/// Bounds the memory one message's pictures take.
const MAX_PICTURES: usize = 8;

/// The person pressed a button that answers.
pub struct Pressed(pub Choice);

impl EventEmitter<Pressed> for SurfaceView {}

/// The one button that answers. It is drawn below the message, next to the
/// person's own words, instead of inside the surface.
pub struct MainButton {
    pub label: String,
    /// What it answers now, or what is still missing.
    pub choice: Result<Choice, String>,
}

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
    /// Shared with the mail, so what was entered outlives the window.
    surface: Rc<RefCell<Surface>>,
    /// Scrolls the message this surface is part of.
    scroll: ScrollHandle,
    /// Whether the sender is on this machine, so its file paths are ours.
    local: bool,
    fields: HashMap<NodeId, (Field, Subscription)>,
    open_tabs: HashMap<NodeId, usize>,
    /// The only button that answers, unless there are several.
    main_button: Option<NodeId>,
    /// The focus of each button that answers.
    buttons: HashMap<NodeId, FocusHandle>,
    hovered: Option<NodeId>,
    pictures: HashMap<String, Picture>,
    /// The URL of the picture the person asked to see large.
    enlarged: Option<String>,
    problem: Option<SharedString>,
    /// The part the person was led to, until something is entered.
    pointed_out: Option<NodeId>,
    /// Whether it still has to be brought into view.
    is_leading: Rc<Cell<bool>>,
    disabled: bool,
}

impl SurfaceView {
    pub fn new(
        surface: Rc<RefCell<Surface>>,
        local: bool,
        scroll: ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            surface,
            scroll,
            local,
            fields: HashMap::new(),
            open_tabs: HashMap::new(),
            main_button: None,
            buttons: HashMap::new(),
            hovered: None,
            pictures: HashMap::new(),
            enlarged: None,
            problem: None,
            pointed_out: None,
            is_leading: Rc::default(),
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

    /// Stops or allows changing and answering.
    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            cx.notify();
        }
    }

    pub fn main_button(&self) -> Option<MainButton> {
        let id = self.main_button?;
        let mut surface = self.surface.borrow_mut();
        let label = button_label(&surface, surface.node(id)?);
        let choice = surface.choice(id).map_err(|error| format!("{error:#}"));
        Some(MainButton { label, choice })
    }

    /// The part the main button waits for.
    pub fn awaited(&self) -> Option<NodeId> {
        self.surface.borrow().awaited(self.main_button?)
    }

    /// Brings `part` into view and marks it.
    pub fn lead_to(&mut self, part: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        let surface = self.surface.clone();
        let surface = surface.borrow();
        for node in surface.nodes() {
            for (index, tab) in surface::entries(node, "tabs").into_iter().enumerate() {
                if let Some(Prop::Node(child)) = surface::field(tab, "child")
                    && surface.contains(*child, part)
                {
                    self.open_tabs.insert(node.id, index);
                }
            }
        }
        self.pointed_out = Some(part);
        self.is_leading.set(true);
        if let Some((field, _)) = self.fields.get(&part) {
            field.focus(window, cx);
        }
        cx.notify();
    }

    /// Whether buttons inside the surface answer.
    pub fn has_buttons(&self) -> bool {
        self.main_button.is_none() && !self.buttons.is_empty()
    }

    /// What the button under the pointer or the keyboard focus answers.
    pub fn pointed_choice(&self, window: &Window) -> Option<Choice> {
        let focused = || {
            let mut buttons = self.buttons.iter();
            buttons.find_map(|(id, focus)| focus.is_focused(window).then_some(*id))
        };
        let id = self.hovered.or_else(focused)?;
        self.surface.borrow_mut().choice(id).ok()
    }

    /// Brings the text fields and pictures in line with the surface.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut inputs = Vec::new();
        let mut urls = Vec::new();
        let surface = self.surface.clone();
        let surface = surface.borrow();
        let answering = surface.answering_buttons();
        self.main_button = match answering[..] {
            [only] => Some(only),
            _ => None,
        };
        self.buttons.retain(|id, _| answering.contains(id));
        for id in answering {
            self.buttons.entry(id).or_insert_with(|| cx.focus_handle());
        }
        self.hovered = self.hovered.filter(|id| self.buttons.contains_key(id));
        for node in surface.nodes() {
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
        drop(surface);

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
        if self.disabled {
            return;
        }
        self.pointed_out = None;
        let entered = self.surface.borrow_mut().enter(node, value);
        self.problem = entered
            .err()
            .map(|error| format!("입력을 저장하지 못했습니다: {error:#}").into());
        self.sync(window, cx);
    }

    fn press(&mut self, node: NodeId, cx: &mut Context<Self>) {
        // A second click can arrive before the disabled button is drawn.
        if self.disabled {
            return;
        }
        let choice = self.surface.borrow_mut().choice(node);
        self.problem = None;
        match choice {
            Ok(choice) => cx.emit(Pressed(choice)),
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    /// Whether nothing is left of `id` without the main button.
    fn is_bare(&self, surface: &Surface, id: NodeId) -> bool {
        if self.main_button == Some(id) {
            return true;
        }
        let Some(node) = surface.node(id) else {
            return true;
        };
        match (surface::kind(node), node.prop("children")) {
            (Some("Column" | "Row"), Some(Prop::Nodes(ids))) => {
                ids.iter().all(|id| self.is_bare(surface, *id))
            }
            (Some("Card"), _) => match node.prop("child") {
                Some(Prop::Node(child)) => self.is_bare(surface, *child),
                _ => true,
            },
            _ => false,
        }
    }

    fn children(
        &self,
        surface: &Surface,
        prop: Option<&Prop>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let ids = match prop {
            Some(Prop::Node(id)) => std::slice::from_ref(id),
            Some(Prop::Nodes(ids)) => ids.as_slice(),
            _ => &[],
        };
        ids.iter()
            .filter(|id| !self.is_bare(surface, **id))
            .map(|id| self.draw(surface, *id, cx))
            .collect()
    }

    fn draw(&self, surface: &Surface, id: NodeId, cx: &mut Context<Self>) -> AnyElement {
        let Some(node) = surface.node(id) else {
            return Empty.into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let name = |part: &str| -> SharedString { format!("{}:{part}", node.instance_id).into() };
        let content = match surface::kind(node) {
            Some("Text") => {
                let text = surface::text(node, "text").to_owned();
                let text = div().child(rich_text(name("text"), text));
                match surface::text(node, "variant") {
                    "caption" => text.text_size(theme::SMALL).text_color(muted),
                    _ => text.text_size(theme::READING),
                }
            }
            Some("Column") => div()
                .flex()
                .flex_col()
                .gap(if self.is_root(surface, id) {
                    px(18.)
                } else {
                    px(10.)
                })
                .children(self.children(surface, node.prop("children"), cx)),
            Some("Row") => div()
                .flex()
                .gap_3()
                .when(has_loose_buttons(surface, node), |row| row.flex_wrap())
                .children(self.children(surface, node.prop("children"), cx)),
            Some("Card") => div()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::BLOCK))
                .children(self.children(surface, node.prop("child"), cx)),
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
                    .children(self.children(surface, child, cx))
            }
            Some("Image") => div().child(reveal(
                name("place"),
                &self.scroll,
                self.draw_picture(
                    name("image"),
                    surface::text(node, "url").to_owned(),
                    surface::text(node, "description").to_owned(),
                    cx,
                ),
            )),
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
                        let place = name(&format!("{value}:place"));
                        let choose = cx.listener(move |this: &mut Self, _: &bool, window, cx| {
                            let next = this
                                .surface
                                .borrow()
                                .node(id)
                                .map(|node| surface::after_choosing(node, &value));
                            if let Some(next) = next {
                                this.enter(id, next, window, cx);
                            }
                        });
                        let option = if many {
                            let option = Checkbox::new(key).label(label).checked(on);
                            let option = option.disabled(self.disabled).on_click(choose);
                            option_row(option, on).into_any_element()
                        } else {
                            let option = Radio::new(key).label(label).checked(on);
                            let option = option.disabled(self.disabled).on_click(choose);
                            option_row(option, on).into_any_element()
                        };
                        reveal(place, &self.scroll, option).into_any_element()
                    })
                    .collect();
                labelled(surface::text(node, "label"), options)
            }
            Some("CheckBox") => {
                let on = surface::value(node, "value") == Some(&Value::Bool(true));
                let label = surface::text(node, "label").to_owned();
                div().child(reveal(
                    name("place"),
                    &self.scroll,
                    Checkbox::new(name("check"))
                        .label(label)
                        .checked(on)
                        .disabled(self.disabled)
                        .on_click(cx.listener(move |this, on: &bool, window, cx| {
                            this.enter(id, json!(on), window, cx);
                        })),
                ))
            }
            Some("TextField") => {
                let label = surface::text(node, "label");
                let input = self.fields.get(&id).map(|(field, _)| match field {
                    Field::Line(state) => Input::new(state)
                        .aria_label(label.to_owned())
                        .disabled(self.disabled)
                        .bg(rgb(theme::FIELD))
                        .into_any_element(),
                    Field::Lines(state) => Textarea::new(state)
                        .aria_label(label.to_owned())
                        .disabled(self.disabled)
                        .bg(rgb(theme::FIELD))
                        .into_any_element(),
                });
                let input = input
                    .map(|input| reveal(name("place"), &self.scroll, input).into_any_element());
                labelled(label, input)
            }
            Some("Button") => div().flex().child(reveal(
                name("place"),
                &self.scroll,
                self.draw_button(surface, node, cx),
            )),
            other => div()
                .text_size(theme::SMALL)
                .text_color(muted)
                .child(match other {
                    Some(kind) => {
                        let name = surface::undrawn(kind).unwrap_or(kind);
                        format!("아직 보여 드리지 못하는 항목: {name}")
                    }
                    None => format!("알 수 없는 항목: {}", node.component_id),
                }),
        };

        let failed = node.validation.iter().flat_map(|checks| &checks.errors);
        let failed = failed.map(|message| {
            div()
                .text_size(theme::SMALL)
                .text_color(muted)
                .child(message.clone())
        });
        let is_pointed_out = self.pointed_out == Some(id);
        let content = content
            .children(failed)
            .when(is_pointed_out, |part| {
                part.p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(theme::WARNING))
            })
            .when(is_pointed_out && self.is_leading.get(), |part| {
                let (scroll, is_leading) = (self.scroll.clone(), self.is_leading.clone());
                part.on_children_prepainted(move |bounds, window, _| {
                    let whole = bounds.into_iter().reduce(|all, child| all.union(&child));
                    if let Some(whole) = whole
                        && is_leading.replace(false)
                    {
                        bring_into_view(whole, &scroll, window);
                    }
                })
            });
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

    fn is_root(&self, surface: &Surface, id: NodeId) -> bool {
        surface.root() == Some(id)
    }

    fn draw_button(&self, surface: &Surface, node: &Node, cx: &mut Context<Self>) -> Button {
        let id = node.id;
        let button = Button::new(SharedString::from(format!("{}:button", node.instance_id)))
            .label(button_label(surface, node));
        let button = match surface::text(node, "variant") {
            "primary" => button.primary(),
            "borderless" => button.ghost(),
            _ => button.outline(),
        };
        if let Some(address) = surface::link(node).map(str::to_owned) {
            return button
                .disabled(!is_web(&address))
                .tooltip(address.clone())
                .on_click(move |_, _, cx| open_link(&address, cx));
        }
        let button = match self.buttons.get(&id) {
            Some(focus) => button.track_focus(focus),
            None => button,
        };
        button
            .disabled(self.disabled || surface::is_blocked(node))
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                if *over {
                    this.hovered = Some(id);
                } else if this.hovered == Some(id) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.press(id, cx)))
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
            .rounded(px(6.))
            .overflow_hidden()
            .bg(rgb(theme::WINDOW))
            .text_size(theme::SMALL)
            .text_color(muted);
        match self.pictures.get(&url) {
            Some(Picture::Ready(image)) => frame.child(
                div()
                    .id(id)
                    .size_full()
                    .cursor_pointer()
                    .role(accesskit::Role::Button)
                    .aria_label(format!("{description} 크게 보기"))
                    .focusable()
                    .tab_index(0)
                    .rounded(px(6.))
                    .border_2()
                    .border_color(transparent_black())
                    .focus_visible(|frame| frame.border_color(rgb(theme::ACCENT_INK)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.enlarged = Some(url.clone());
                        cx.notify();
                    }))
                    .child(picture(image)),
            ),
            Some(Picture::Refused(reason)) => frame
                .flex_col()
                .gap_2()
                .p_3()
                .child(Icon::empty().path("icons/image-off.svg").size(px(24.)))
                .child(
                    div()
                        .text_center()
                        .child(format!("{description}: {reason}")),
                ),
            Some(Picture::Loading) | None => frame.child("사진을 여는 중"),
        }
    }
}

pub fn picture(image: &Arc<RenderImage>) -> Img {
    img(image.clone())
        .size_full()
        .object_fit(ObjectFit::Contain)
}

/// Whether `row` holds buttons and shares its width by no weights. They go to
/// the next line where the row is too narrow, instead of losing their text.
fn has_loose_buttons(surface: &Surface, row: &Node) -> bool {
    let Some(Prop::Nodes(ids)) = row.prop("children") else {
        return false;
    };
    let nodes = || ids.iter().filter_map(|id| surface.node(*id));
    nodes().any(|node| surface::kind(node) == Some("Button"))
        && nodes().all(|node| surface::value(node, "weight").is_none())
}

/// The text of the button's child.
fn button_label(surface: &Surface, button: &Node) -> String {
    let child = match button.prop("child") {
        Some(Prop::Node(child)) => surface.node(*child),
        _ => None,
    };
    child
        .map(|child| surface::text(child, "text").trim().to_owned())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "보내기".into())
}

/// The whole row is the option, so the click target is not only its mark.
fn option_row<T: Styled>(option: T, on: bool) -> T {
    let (edge, behind) = if on {
        (theme::ACCENT_INK, theme::SELECTED)
    } else {
        (theme::LINE, theme::BLOCK)
    };
    option
        .w_full()
        .px_3()
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(edge))
        .bg(rgb(behind))
}

fn labelled(label: &str, content: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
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
        let surface = self.surface.clone();
        let surface = surface.borrow();
        let root = surface.root().filter(|root| !self.is_bare(&surface, *root));
        let root = root.map(|root| self.draw(&surface, root, cx));
        let problem = self.problem.clone().map(|problem| {
            div()
                .mt_2()
                .text_size(theme::SMALL)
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

    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{ScrollHandle, TestAppContext, px};

    use super::{Picture, Pressed, SurfaceView};
    use crate::surface::Surface;
    use crate::surface::tests::{COMPARE, find};

    fn shared(block: &str) -> Rc<RefCell<Surface>> {
        Rc::new(RefCell::new(Surface::parse(block).unwrap()))
    }

    #[gpui_kit::test]
    fn choosing_and_typing_decide_what_the_main_button_answers(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let surface = shared(COMPARE);
        let held = surface.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(held, true, ScrollHandle::new(), window, cx)
        });

        cx.update(|window, cx| window.render_frame(cx));
        view.read_with(cx, |view, _| {
            let button = view.main_button().unwrap();
            assert_eq!(button.label, "이걸로 결정");
            assert!(button.choice.is_err(), "nothing is chosen yet");
            assert!(!view.has_buttons());
        });
        cx.update(|window, _| {
            assert!(window.try_find("send:button").is_none(), "drawn elsewhere");
        });

        cx.update(|window, cx| {
            window.click("pick:b", cx);
            window.render_frame(cx);
        });
        let field = view.read_with(cx, |view, _| {
            view.fields[&find(&view.surface.borrow(), "note")].0.clone()
        });
        cx.update(|window, cx| {
            field.focus(window, cx);
            window.input("여백이 좋아요", cx);
            window.render_frame(cx);
        });
        view.read_with(cx, |view, _| {
            let choice = view.main_button().unwrap().choice.unwrap();
            assert_eq!(choice.text, "시안 b 선택. 메모: 여백이 좋아요");
        });

        // Another window shows what was entered in the first.
        let (again, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(surface, true, ScrollHandle::new(), window, cx)
        });
        again.read_with(cx, |view, cx| {
            let note = &view.fields[&find(&view.surface.borrow(), "note")].0;
            assert_eq!(note.value(cx), "여백이 좋아요");
        });
    }

    #[gpui_kit::test]
    fn one_of_several_buttons_answers_in_place(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let button = |id: &str| {
            serde_json::json!({"id": id, "component": "Button", "child": "text",
                "action": {"event": {"name": id}}})
        };
        let block = serde_json::json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [
                {"id": "root", "component": "Row", "children": ["yes", "no"]},
                button("yes"), button("no"),
                {"id": "text", "component": "Text", "text": "가기"}]}});
        let surface = shared(&block.to_string());
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(surface, true, ScrollHandle::new(), window, cx)
        });
        let pressed = Rc::new(RefCell::new(Vec::new()));
        let heard = pressed.clone();
        let _presses = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, Pressed(choice), _| {
                heard.borrow_mut().push(choice.text.clone());
            })
        });

        cx.update(|window, cx| window.render_frame(cx));
        cx.update(|window, cx| {
            assert!(view.read(cx).has_buttons());
            window.hover("no:button", cx);
        });
        cx.update(|window, cx| {
            let choice = view.read(cx).pointed_choice(window).unwrap();
            assert_eq!(choice.text, "[no]");
            window.click("yes:button", cx);
        });
        assert_eq!(*pressed.borrow(), ["[yes]"]);

        view.update(cx, |view, cx| view.set_disabled(true, cx));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("no:button", cx);
        });
        assert_eq!(
            pressed.borrow().len(),
            1,
            "a stopped surface answers nothing"
        );
    }

    #[gpui_kit::test]
    fn buttons_that_do_not_fit_go_to_the_next_line(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let ids: Vec<String> = (0..12).map(|id| format!("b{id}")).collect();
        let mut components = vec![
            serde_json::json!({"id": "root", "component": "Row", "children": ids}),
            serde_json::json!({"id": "text", "component": "Text", "text": "내일 오전에 배포하기"}),
        ];
        components.extend(ids.iter().map(|id| {
            serde_json::json!({"id": id, "component": "Button", "child": "text",
                "action": {"event": {"name": id}}})
        }));
        let block = serde_json::json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": components}});
        let surface = shared(&block.to_string());
        let (_view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(surface, true, ScrollHandle::new(), window, cx)
        });
        cx.simulate_resize(gpui_kit::size(px(500.), px(400.)));
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let (first, last) = (
                window.find("b0:button").bounds(),
                window.find("b11:button").bounds(),
            );
            assert!(last.top() >= first.bottom(), "{first:?} {last:?}");
            assert_eq!(last.size, first.size);
        });
    }

    #[gpui_kit::test]
    fn a_picture_from_another_machine_says_why_it_is_missing(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(shared(COMPARE), false, ScrollHandle::new(), window, cx)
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

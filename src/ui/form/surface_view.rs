//! Draws an A2UI surface with this app's own components.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use a2ui_runtime::{Node, NodeId, Prop};
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::domain::offer::MainButton;
use crate::domain::surface::{self, Choice, Surface};
use crate::domain::values;
use crate::media;
use crate::ui::form::figure;
use crate::ui::form::icon;
use crate::ui::form::input_view::{self, Field};
use crate::ui::form::rank::{Entry, rank};
use crate::ui::shared::reveal::{bring_into_view, reveal};
use crate::ui::shared::rich_text::{is_web, open_link, rich_text};
use crate::ui::shared::theme;

const CHIP: Rems = rems(1.9);
const PICTURE_HEIGHT: Pixels = px(260.);
/// Bounds the memory one message's pictures take.
const MAX_PICTURES: usize = 8;

/// The person pressed a button that answers.
pub struct Pressed(pub Choice);

impl EventEmitter<Pressed> for SurfaceView {}

/// Where parts are drawn: in the message, or in the dialog over it.
#[derive(Clone, Copy)]
struct Place<'a> {
    surface: &'a Surface,
    /// What scrolls them.
    scroll: &'a ScrollHandle,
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
    /// The tables, charts and structures, each with how it is looked at.
    figures: HashMap<NodeId, AnyView>,
    open_tabs: HashMap<NodeId, usize>,
    /// The folding parts that are not as the sender left them.
    turned: HashSet<NodeId>,
    /// The open dialogs, the last one on top.
    dialogs: Vec<NodeId>,
    dialog_scroll: ScrollHandle,
    dialog_focus: FocusHandle,
    /// Whether the dialog that was just opened still waits for the focus.
    is_starting: Rc<Cell<bool>>,
    /// Lies before what is in the dialog, and before the part the person was
    /// led to: the focus goes on from there.
    dialog_start: FocusHandle,
    part_start: FocusHandle,
    /// The focus of what opens each dialog.
    handles: HashMap<NodeId, FocusHandle>,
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
            figures: HashMap::new(),
            open_tabs: HashMap::new(),
            turned: HashSet::new(),
            dialogs: Vec::new(),
            dialog_scroll: ScrollHandle::new(),
            dialog_focus: cx.focus_handle(),
            is_starting: Rc::default(),
            dialog_start: cx.focus_handle(),
            part_start: cx.focus_handle(),
            handles: HashMap::new(),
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
            self.close_fields(cx);
            cx.notify();
        }
    }

    /// Closes the calendars and the like, which would lie open again with the
    /// next drawing of their field.
    fn close_fields(&self, cx: &mut App) {
        for (field, _) in self.fields.values() {
            field.close(cx);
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
        self.dialogs.clear();
        for node in surface.nodes() {
            let holds = |name| {
                surface::child(node, name).is_some_and(|child| surface.contains(child, part))
            };
            if surface::kind(node) == Some("Collapsible") && holds("child") && !self.is_open(node) {
                self.turn(node.id);
            }
            if surface::kind(node) == Some("Modal") && holds("content") {
                self.dialogs.push(node.id);
            }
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
        if !self.dialogs.is_empty() {
            self.dialog_scroll.set_offset(Point::default());
            window.focus(&self.dialog_focus, cx);
        }
        cx.notify();
    }

    fn is_open(&self, fold: &Node) -> bool {
        let sent = surface::value(fold, "open") == Some(&Value::Bool(true));
        sent != self.turned.contains(&fold.id)
    }

    /// Opens every folding part, so that nothing is left to look for.
    pub fn unfold(&mut self) {
        let surface = self.surface.clone();
        let surface = surface.borrow();
        for node in surface.nodes() {
            if surface::kind(node) == Some("Collapsible") && !self.is_open(node) {
                self.turn(node.id);
            }
        }
    }

    fn turn(&mut self, fold: NodeId) {
        if !self.turned.remove(&fold) {
            self.turned.insert(fold);
        }
    }

    fn open_dialog(&mut self, dialog: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        self.dialogs.push(dialog);
        self.dialog_scroll.set_offset(Point::default());
        window.focus(&self.dialog_focus, cx);
        self.is_starting.set(true);
        cx.notify();
    }

    /// What scrolls the open dialog.
    pub fn dialog_scroll(&self) -> Option<&ScrollHandle> {
        (!self.dialogs.is_empty()).then_some(&self.dialog_scroll)
    }

    /// Closes what lies over the message: the picture, or else the last
    /// dialog. Tells whether there was any.
    pub fn close_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.enlarged.take().is_none() {
            let Some(dialog) = self.dialogs.pop() else {
                return false;
            };
            self.dialog_scroll.set_offset(Point::default());
            self.close_fields(cx);
            if let Some(trigger) = self.handles.get(&dialog) {
                window.focus(trigger, cx);
            }
        }
        cx.notify();
        true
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

    /// Brings the inputs and pictures in line with the surface.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

        let nodes = surface.nodes();
        let dialogs = nodes
            .iter()
            .filter_map(|node| surface::child(node, "content"));
        let dialogs: Vec<NodeId> = dialogs.collect();
        let is_kept = |id: &NodeId| nodes.iter().any(|node| node.id == *id);
        self.fields.retain(|id, _| is_kept(id));
        self.figures.retain(|id, _| is_kept(id));
        self.dialogs.retain(is_kept);
        self.handles.retain(|id, _| is_kept(id));
        let mut urls = Vec::new();
        for node in &nodes {
            let id = node.id;
            match surface::kind(node) {
                Some("Image") => urls.push(surface::text(node, "url").to_owned()),
                Some("Modal" | "DateTimeInput") => {
                    self.handles.entry(id).or_insert_with(|| cx.focus_handle());
                }
                _ => {}
            }
            if let Some(shown) = surface.figure(node) {
                let in_dialog = dialogs.iter().any(|dialog| surface.contains(*dialog, id));
                let scroll = if in_dialog {
                    &self.dialog_scroll
                } else {
                    &self.scroll
                };
                let view = || figure::view(shown, scroll, cx);
                self.figures.entry(id).or_insert_with(view);
                continue;
            }
            if let Some((field, _)) = self.fields.get_mut(&id) {
                field.show(node, window, cx);
                continue;
            }
            let view = cx.weak_entity();
            let enter = move |value, window: &mut Window, cx: &mut App| {
                // The view can be gone before the last event of its input.
                let _ = view.update(cx, |view, cx| view.enter(id, value, window, cx));
            };
            if let Some(field) = Field::new(node, Box::new(enter), window, cx) {
                self.fields.insert(id, field);
            }
        }
        self.load_pictures(urls, cx);
        cx.notify();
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

    /// What lies over the message: the picture the person asked to see large,
    /// or an open dialog. The window draws it, as it covers the whole panel.
    pub fn over(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let over: Vec<AnyElement> = self
            .draw_dialog(cx)
            .into_iter()
            // The dialog stays below, as the focus is in it.
            .chain(self.draw_enlarged(cx))
            .collect();
        let over = (!over.is_empty()).then(|| div().absolute().inset_0().children(over));
        over.map(IntoElement::into_any_element)
    }

    fn draw_enlarged(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let Picture::Ready(image) = self.pictures.get(self.enlarged.as_ref()?)? else {
            return None;
        };
        let closed = cx.listener(|this, _, window, cx| {
            this.close_top(window, cx);
        });
        let enlarged = div()
            .id("enlarged")
            .absolute()
            .inset_0()
            .overflow_hidden()
            .occlude()
            .bg(rgb(theme::WINDOW))
            .cursor_pointer()
            .role(accesskit::Role::Button)
            .aria_label("사진 닫기")
            .on_click(closed)
            .child(div().absolute().inset_2().child(picture(image)));
        Some(enlarged.into_any_element())
    }

    fn draw_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let surface = self.surface.borrow();
        let dialog = surface.node(*self.dialogs.last()?)?;
        let title = trigger_label(&surface, dialog);
        let place = Place {
            surface: &surface,
            scroll: &self.dialog_scroll,
        };
        let content = self.children(place, dialog.prop("content"), cx);
        let view = cx.weak_entity();
        let close = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |view, cx| view.close_top(window, cx));
        };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .pl(px(18.))
            .pr(px(10.))
            .py(px(10.))
            .border_b_1()
            .border_color(rgb(theme::LINE))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
            .child(
                Button::new("close-dialog")
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .accessibility_label("닫기")
                    .on_click(close.clone()),
            );
        let (start, is_starting) = (self.dialog_start.clone(), self.is_starting.clone());
        let foot = div()
            .flex()
            .flex_none()
            .justify_end()
            .px(px(18.))
            .py(px(12.))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .child(Button::new("done").outline().label("확인").on_click(close));
        let card = div()
            .id("dialog-card")
            .flex()
            .flex_col()
            .w_full()
            .max_w(rems(35.))
            .max_h_full()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(theme::EDGE))
            .bg(rgb(theme::PANEL))
            .occlude()
            .role(accesskit::Role::Dialog)
            .aria_label(title)
            .key_context("PartDialog")
            .track_focus(&self.dialog_focus)
            .focus_trap("dialog", &self.dialog_focus)
            .child(head)
            .child(
                begins(div(), &self.dialog_start)
                    .on_children_prepainted(move |_, window, cx| {
                        if is_starting.replace(false) {
                            focus_after(&start, window, cx);
                        }
                    })
                    .id("dialog-content")
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.dialog_scroll)
                    .p(px(18.))
                    .children(content),
            )
            .child(foot);
        Some(
            div()
                .id("behind-dialog")
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .bg(black().opacity(0.55))
                .child(card)
                .into_any_element(),
        )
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
            (Some("Column" | "Row" | "List"), Some(Prop::Nodes(ids))) => {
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
        place: Place,
        prop: Option<&Prop>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let ids = match prop {
            Some(Prop::Node(id)) => std::slice::from_ref(id),
            Some(Prop::Nodes(ids)) => ids.as_slice(),
            _ => &[],
        };
        ids.iter()
            .filter(|id| !self.is_bare(place.surface, **id))
            .map(|id| self.draw(place, *id, cx))
            .collect()
    }

    fn draw(&self, place: Place, id: NodeId, cx: &mut Context<Self>) -> AnyElement {
        let Place { surface, scroll } = place;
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
                .children(self.children(place, node.prop("children"), cx)),
            Some("Row") => div()
                .flex()
                .gap_3()
                .when(has_loose_buttons(surface, node), |row| row.flex_wrap())
                .children(self.children(place, node.prop("children"), cx)),
            Some("List") => {
                let across = surface::text(node, "direction") == "horizontal";
                let list = div().flex().gap_2();
                let list = match surface::text(node, "align") {
                    "start" => list.items_start(),
                    "center" => list.items_center(),
                    "end" => list.items_end(),
                    _ => list,
                };
                // One that does not fit goes on below, where it can be seen.
                let list = if across {
                    list.flex_wrap()
                } else {
                    list.flex_col()
                };
                list.children(self.children(place, node.prop("children"), cx))
            }
            Some("Collapsible") => self.draw_fold(place, node, cx),
            Some("Modal") => {
                let label = trigger_label(surface, node);
                let trigger = surface::child(node, "trigger").and_then(|id| surface.node(id));
                let button = Button::new(name("open")).label(label);
                let button = match trigger.map(|trigger| surface::text(trigger, "variant")) {
                    Some("primary") => button.primary(),
                    Some("borderless") => button.ghost(),
                    _ => button.outline(),
                };
                let button = match self.handles.get(&id) {
                    Some(focus) => button.track_focus(focus),
                    None => button,
                };
                let button = button.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_dialog(id, window, cx);
                }));
                div().flex().child(reveal(name("place"), scroll, button))
            }
            Some("Table" | "Chart" | "Structure") => {
                div().w_full().children(self.figures.get(&id).cloned())
            }
            Some("Alert") => alert(node, name("text")),
            Some("Icon") => div().flex().children(icon::draw(surface, node)),
            Some("Video") => played(node, "film", "동영상"),
            Some("AudioPlayer") => played(node, "music", "소리"),
            Some("Card") => div()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .border_color(rgb(theme::LINE))
                .bg(rgb(theme::BLOCK))
                .children(self.children(place, node.prop("child"), cx)),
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
                    .children(self.children(place, child, cx))
            }
            Some("Image") => div().child(reveal(
                name("place"),
                scroll,
                self.draw_picture(
                    name("image"),
                    surface::text(node, "url").to_owned(),
                    surface::text(node, "description").to_owned(),
                    cx,
                ),
            )),
            Some("ChoicePicker") if !input_view::is_menu(node) => {
                self.draw_options(place, node, cx)
            }
            Some("CheckBox" | "Switch") if self.disabled => {
                labelled(node, [input_view::locked(node)])
            }
            Some("CheckBox") => {
                let on = surface::value(node, "value") == Some(&Value::Bool(true));
                let label = surface::text(node, "label").to_owned();
                div().child(reveal(
                    name("place"),
                    scroll,
                    Checkbox::new(name("check"))
                        .label(label)
                        .checked(on)
                        .on_click(cx.listener(move |this, on: &bool, window, cx| {
                            this.enter(id, json!(on), window, cx);
                        })),
                ))
            }
            Some("Switch") => {
                let on = surface::value(node, "value") == Some(&Value::Bool(true));
                div().child(reveal(
                    name("place"),
                    scroll,
                    Switch::new(name("switch"))
                        .label(surface::text(node, "label").to_owned())
                        .checked(on)
                        .on_click(cx.listener(move |this, on: &bool, window, cx| {
                            this.enter(id, json!(on), window, cx);
                        })),
                ))
            }
            Some("Rating") => {
                let held = values::number(node, "value").unwrap_or(0.);
                // The library's own covers the star that has the focus.
                let stars = (1..=values::stars(node)).map(|star| {
                    let lit = star as f64 <= held;
                    let path = if lit {
                        "icons/star-fill.svg"
                    } else {
                        "icons/star.svg"
                    };
                    let icon = Icon::empty().path(path).size(rems(1.35));
                    // The star that is held gives the rating back.
                    let given = (star as f64 != held).then_some(star);
                    Button::new(name(&format!("star-{star}")))
                        .ghost()
                        .icon(icon.text_color(rgb(if lit { theme::WARNING } else { theme::MUTED })))
                        .accessibility_label(format!("별 {star}개"))
                        .toggled(lit)
                        .disabled(self.disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.enter(id, json!(given), window, cx);
                        }))
                });
                // The first star is in line with the label, not the edge of its button.
                let stars = div().flex().ml(px(-8.)).children(stars);
                let stars = reveal(name("place"), scroll, stars);
                labelled(node, [stars.into_any_element()])
            }
            Some("Rank") => {
                let options = surface::entries(node, "options");
                let label_of = |value: &str| {
                    let mut options = options.iter();
                    let option =
                        options.find(|option| surface::field_text(option, "value") == value)?;
                    Some(surface::field_text(option, "label").to_owned())
                };
                let entries = values::order(node).into_iter().map(|value| Entry {
                    label: label_of(&value).unwrap_or_default(),
                    value,
                });
                let view = cx.weak_entity();
                let on_move = (!self.disabled).then(|| {
                    Rc::new(move |from, to, window: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |this, cx| this.reorder(id, from, to, window, cx));
                    }) as Rc<dyn Fn(usize, usize, &mut Window, &mut App)>
                });
                let rows = rank(id, &name("rank"), entries.collect(), on_move);
                let rows = reveal(name("place"), scroll, rows);
                labelled(node, [rows.into_any_element()])
            }
            Some("DateTimeInput") if !self.disabled && input_view::waits_for_time(node) => {
                let ask = Button::new(name("ask"))
                    .outline()
                    .icon(Icon::empty().path("icons/clock.svg"))
                    .label("시각 고르기")
                    .when_some(self.handles.get(&id), |ask, focus| ask.track_focus(focus))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let first = this.surface.borrow().node(id).map(values::first_time);
                        if let Some(first) = first {
                            this.enter(id, first, window, cx);
                        }
                        if let Some((field, _)) = this.fields.get(&id) {
                            field.focus(window, cx);
                        }
                    }));
                let ask = reveal(name("place"), scroll, div().flex().child(ask));
                labelled(node, [ask.into_any_element()])
            }
            // The amount is in the frame, not beside the label.
            Some("Slider") if self.disabled => named(node, None, [input_view::locked(node)]),
            Some(
                "TextField" | "Number" | "Slider" | "DateTimeInput" | "ColorPicker"
                | "ChoicePicker",
            ) => {
                let field = self.fields.get(&id);
                let field = field.map(|(field, _)| field.draw(node, self.disabled));
                let field =
                    field.map(|field| reveal(name("place"), scroll, field).into_any_element());
                labelled(node, field)
            }
            Some("Button") => div().flex().child(reveal(
                name("place"),
                scroll,
                self.draw_button(surface, node, cx),
            )),
            other => div()
                .text_size(theme::SMALL)
                .text_color(muted)
                .child(match other {
                    Some(kind) => format!("아직 보여 드리지 못하는 항목: {kind}"),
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
        let refused = values::refusal(node).map(|why| {
            div()
                .text_size(theme::SMALL)
                .text_color(rgb(theme::WARNING))
                .child(why)
        });
        let content = content
            .children(failed)
            .children(refused)
            .when(is_pointed_out, |part| {
                part.p_3()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(rgb(theme::WARNING))
            })
            .when(is_pointed_out, |part| begins(part, &self.part_start))
            .when(is_pointed_out && self.is_leading.get(), |part| {
                let (scroll, is_leading) = (scroll.clone(), self.is_leading.clone());
                let start = self.part_start.clone();
                part.on_children_prepainted(move |bounds, window, cx| {
                    let whole = bounds.into_iter().reduce(|all, child| all.union(&child));
                    if let Some(whole) = whole
                        && is_leading.replace(false)
                    {
                        bring_into_view(whole, &scroll, window);
                        focus_after(&start, window, cx);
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

    /// The options of a ChoicePicker, one below the other or as chips.
    fn draw_options(&self, place: Place, node: &Node, cx: &mut Context<Self>) -> Div {
        let id = node.id;
        let chosen = surface::selected(node);
        let many = surface::text(node, "variant") == "multipleSelection";
        let chips = surface::text(node, "displayStyle") == "chips";
        let options = surface::entries(node, "options").into_iter().map(|option| {
            let value = surface::field_text(option, "value").to_owned();
            let label = surface::field_text(option, "label").to_owned();
            let on = chosen.contains(&value.as_str());
            let key: SharedString = format!("{}:{value}", node.instance_id).into();
            let place_key = SharedString::from(format!("{key}:place"));
            let choose = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let next = this
                    .surface
                    .borrow()
                    .node(id)
                    .map(|node| surface::after_choosing(node, &value));
                if let Some(next) = next {
                    this.enter(id, next, window, cx);
                }
            };
            let option = if chips && self.disabled {
                locked_chip(label, on).into_any_element()
            } else if chips {
                chip(key, label, on)
                    .on_click(cx.listener(move |this, _, window, cx| choose(this, window, cx)))
                    .into_any_element()
            } else {
                let choose =
                    cx.listener(move |this, _: &bool, window, cx| choose(this, window, cx));
                if many {
                    let option = Checkbox::new(key).label(label).checked(on);
                    let option = option.disabled(self.disabled).on_click(choose);
                    option_row(option, on).into_any_element()
                } else {
                    let option = Radio::new(key).label(label).checked(on);
                    let option = option.disabled(self.disabled).on_click(choose);
                    option_row(option, on).into_any_element()
                }
            };
            reveal(place_key, place.scroll, option).into_any_element()
        });
        let options: Vec<AnyElement> = options.collect();
        if chips {
            let row = div().flex().flex_wrap().gap(px(6.)).children(options);
            labelled(node, [row.into_any_element()])
        } else {
            labelled(node, options)
        }
    }

    fn draw_fold(&self, place: Place, node: &Node, cx: &mut Context<Self>) -> Div {
        let id = node.id;
        let open = self.is_open(node);
        let sign = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let key = |part: &str| SharedString::from(format!("{}:{part}", node.instance_id));
        let head = div()
            .id(key("fold"))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py(px(10.))
            .rounded(px(10.))
            .cursor_pointer()
            .role(accesskit::Role::Button)
            .aria_label(surface::text(node, "title").to_owned())
            .aria_expanded(open)
            .test_support()
            .focusable()
            .tab_index(0)
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|head| head.border_color(rgb(theme::ACCENT_INK)))
            .hover(|head| head.bg(rgb(theme::HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.turn(id);
                cx.notify();
            }))
            .child(
                Icon::new(sign)
                    .size(rems(0.95))
                    .text_color(rgb(theme::MUTED)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(surface::text(node, "title").to_owned()),
            );
        let content = open.then(|| {
            div()
                .px_3()
                .pb_3()
                .children(self.children(place, node.prop("child"), cx))
        });
        div()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(theme::LINE))
            .bg(rgb(theme::BLOCK))
            .child(reveal(key("place"), place.scroll, head))
            .children(content)
    }

    fn reorder(
        &mut self,
        rank: NodeId,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let order = self.surface.borrow().node(rank).map(values::order);
        if let Some(order) = order {
            self.enter(rank, json!(values::moved(order, from, to)), window, cx);
        }
    }

    fn is_root(&self, surface: &Surface, id: NodeId) -> bool {
        surface.root() == Some(id)
    }

    fn draw_button(&self, surface: &Surface, node: &Node, cx: &mut Context<Self>) -> Button {
        let id = node.id;
        let button =
            Button::new(SharedString::from(format!("{}:button", node.instance_id))).map(|button| {
                match (button_text(surface, node), button_icon(surface, node)) {
                    (Some(label), Some(icon)) => button.icon(icon).label(label),
                    (None, Some(icon)) => button.icon(icon).accessibility_label(ANSWER),
                    (label, None) => button.label(label.unwrap_or_else(|| ANSWER.into())),
                }
            });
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
            .disabled(self.disabled || surface::is_blocked(node) || surface.refused(id).is_some())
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

/// `part` with `start` before all it holds, where Tab does not stop.
fn begins(part: Div, start: &FocusHandle) -> Div {
    part.track_focus(start).tab_index(0).tab_stop(false)
}

/// Moves the focus to the first control after `start`, once this frame is
/// drawn.
fn focus_after(start: &FocusHandle, window: &Window, cx: &mut App) {
    let start = start.clone();
    window.defer(cx, move |window, cx| {
        window.focus(&start, cx);
        window.focus_next(cx);
    });
}

fn picture(image: &Arc<RenderImage>) -> Img {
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

/// The name of a button that has none.
const ANSWER: &str = "보내기";

fn button_label(surface: &Surface, button: &Node) -> String {
    button_text(surface, button).unwrap_or_else(|| ANSWER.into())
}

/// The text inside the button.
fn button_text(surface: &Surface, button: &Node) -> Option<String> {
    first_text(surface, surface::child(button, "child")?)
}

/// The icon inside the button.
fn button_icon(surface: &Surface, button: &Node) -> Option<Icon> {
    let nodes = surface.below(surface::child(button, "child")?);
    nodes
        .into_iter()
        .find_map(|node| match surface::kind(node) {
            Some("Icon") => icon::named(surface, node),
            _ => None,
        })
}

fn first_text(surface: &Surface, node: NodeId) -> Option<String> {
    let nodes = surface.below(node).into_iter();
    let mut texts = nodes.map(|node| surface::text(node, "text").trim());
    texts.find(|text| !text.is_empty()).map(str::to_owned)
}

/// What opens the dialog of `modal`, which is also its title.
fn trigger_label(surface: &Surface, modal: &Node) -> String {
    let label = surface::child(modal, "trigger").and_then(|id| first_text(surface, id));
    label.unwrap_or_else(|| "열기".into())
}

/// A remark in a frame of its colour, with a sign that says the same.
fn alert(node: &Node, id: SharedString) -> Div {
    let (sign, color) = match surface::text(node, "variant") {
        "success" => (IconName::CircleCheck, theme::GOOD),
        "warning" => (IconName::TriangleAlert, theme::WARNING),
        "error" => (IconName::CircleX, theme::BAD),
        _ => (IconName::Info, theme::ACCENT_INK),
    };
    let title = surface::text(node, "title");
    let title = (!title.is_empty()).then(|| {
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title.to_owned())
    });
    let tint: Hsla = rgb(color).into();
    div()
        .flex()
        .gap(px(10.))
        .px_3()
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(tint.opacity(0.45))
        .bg(rgb(theme::BLOCK))
        .child(
            div()
                .flex_none()
                .pt(px(2.))
                .child(Icon::new(sign).size(rems(1.05)).text_color(tint)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .children(title)
                .child(rich_text(id, surface::text(node, "text").to_owned())),
        )
}

/// What this app cannot play: its name and its address.
fn played(node: &Node, sign: &str, name: &str) -> Div {
    let address = surface::text(node, "url").to_owned();
    let about = match surface::text(node, "description") {
        "" => name.to_owned(),
        description => format!("{name}: {description}"),
    };
    let opened = is_web(&address).then(|| {
        let address = address.clone();
        Button::new(SharedString::from(format!("{}:play", node.instance_id)))
            .outline()
            .small()
            .label("열기")
            .on_click(move |_, _, cx| open_link(&address, cx))
    });
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px_3()
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(theme::LINE))
        .bg(rgb(theme::BLOCK))
        .child(
            Icon::empty()
                .path(format!("icons/{sign}.svg"))
                .size(rems(1.15))
                .text_color(rgb(theme::MUTED)),
        )
        .child(
            div().flex_1().min_w_0().child(about).child(
                div()
                    .text_size(theme::SMALL)
                    .text_color(rgb(theme::MUTED))
                    .child(address),
            ),
        )
        .children(opened)
}

/// A short option. The check says that it is chosen, not the colour alone.
fn chip(key: SharedString, label: String, on: bool) -> Button {
    let text = div()
        .flex()
        .items_center()
        .gap_1()
        .min_w_0()
        .when(on, |chip| chip.child(Icon::new(IconName::Check).xsmall()))
        // A long option goes on below instead of losing its end.
        .child(div().min_w_0().whitespace_normal().child(label.clone()));
    let option = Button::new(key)
        .outline()
        .h_auto()
        .min_h(CHIP)
        .max_w_full()
        .px(px(12.))
        .py(px(3.))
        .rounded(px(14.))
        .toggled(on)
        .accessibility_label(label)
        .child(text);
    if on {
        option
            .selected(true)
            .border_color(rgb(theme::ACCENT_INK))
            .bg(rgb(theme::SELECTED))
    } else {
        option
    }
}

/// A chip to read: a disabled one would make the choice hard to see.
fn locked_chip(label: String, on: bool) -> Div {
    let (ink, edge, behind) = if on {
        (theme::INK, theme::ACCENT_INK, theme::SELECTED)
    } else {
        (theme::MUTED, theme::LINE, theme::PANEL)
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .min_h(CHIP)
        .max_w_full()
        .px(px(12.))
        .py(px(3.))
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(edge))
        .bg(rgb(behind))
        .text_color(rgb(ink))
        .when(on, |chip| chip.child(Icon::new(IconName::Check).xsmall()))
        .child(div().min_w_0().child(label))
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
        .pl_3()
        // The library gives the text the whole width and does not count its
        // mark and the gap, so a long text would cross the edge.
        .pr(px(36.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(edge))
        .bg(rgb(behind))
}

/// The label of the input `node`, with what it holds beside it, above
/// `content`.
fn labelled(node: &Node, content: impl IntoIterator<Item = AnyElement>) -> Div {
    named(node, input_view::beside_label(node), content)
}

fn named(
    node: &Node,
    beside: Option<String>,
    content: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let beside = beside.map(|held| div().flex_none().text_color(rgb(theme::MUTED)).child(held));
    let label = div()
        .min_w_0()
        .font_weight(FontWeight::SEMIBOLD)
        .child(surface::text(node, "label").to_owned());
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(div().flex().gap_2().child(label).children(beside))
        .children(content)
}

impl Render for SurfaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let surface = self.surface.clone();
        let surface = surface.borrow();
        let root = surface.root().filter(|root| !self.is_bare(&surface, *root));
        let place = Place {
            surface: &surface,
            scroll: &self.scroll,
        };
        let root = root.map(|root| self.draw(place, root, cx));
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
    use gpui_kit::{ScrollHandle, TestAppContext, VisualTestContext, px};

    use super::{Field, Picture, Pressed, SurfaceView};
    use crate::domain::surface::tests::{COMPARE, FIGURES, PARTS, find};
    use crate::domain::surface::{self, Surface};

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
            let Field::Lines(note) = note else {
                panic!("not a field of several lines")
            };
            assert_eq!(note.read(cx).value(), "여백이 좋아요");
        });
    }

    #[gpui_kit::test]
    fn a_figure_stays_as_the_person_left_it_and_is_no_answer(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(shared(FIGURES), true, ScrollHandle::new(), window, cx)
        });
        cx.update(|window, cx| window.render_frame(cx));
        let kept = view.read_with(cx, |view, _| {
            assert_eq!(view.figures.len(), 4);
            assert!(!view.surface.borrow().has_inputs());
            assert_eq!(view.main_button().unwrap().label, "이대로 진행");
            view.figures.clone()
        });
        view.update_in(cx, |view, window, cx| {
            view.set_disabled(true, cx);
            view.sync(window, cx);
            assert!(view.figures == kept, "the same views");
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(("part", 0_usize), cx);
            window.render_frame(cx);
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

    type Shown<'a> = (
        gpui_kit::Entity<SurfaceView>,
        &'a mut gpui_kit::VisualTestContext,
    );

    fn show_parts(cx: &mut TestAppContext) -> Shown<'_> {
        cx.update(gpui_kit::init);
        let surface = shared(PARTS);
        let (view, cx) = cx.add_window_view(|window, cx| {
            SurfaceView::new(surface, true, ScrollHandle::new(), window, cx)
        });
        cx.simulate_resize(gpui_kit::size(px(800.), px(3000.)));
        cx.update(|window, cx| window.render_frame(cx));
        (view, cx)
    }

    fn click(id: &'static str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        });
        cx.run_until_parked();
    }

    fn is_drawn(id: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
    }

    fn held(view: &SurfaceView, name: &str) -> serde_json::Value {
        view.surface.borrow().data().unwrap()[name].clone()
    }

    fn part(view: &SurfaceView, component: &str) -> a2ui_runtime::NodeId {
        find(&view.surface.borrow(), component)
    }

    fn field(view: &SurfaceView, component: &str) -> Field {
        view.fields[&part(view, component)].0.clone()
    }

    #[gpui_kit::test]
    fn clicks_set_what_an_input_holds(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        for (target, name, expected) in [
            ("kind:steps", "kind", serde_json::json!(["steps"])),
            (
                "areas:tokyo",
                "areas",
                serde_json::json!(["seoul", "tokyo"]),
            ),
            ("areas:seoul", "areas", serde_json::json!(["tokyo"])),
            ("alarm:switch", "rollback", serde_json::json!(false)),
            ("dry:check", "tested", serde_json::json!(true)),
            (
                "order:rank:slow:down",
                "order",
                serde_json::json!(["login", "slow", "image"]),
            ),
            (
                "order:rank:image:up",
                "order",
                serde_json::json!(["login", "image", "slow"]),
            ),
            (
                "order:rank:login:up",
                "order",
                serde_json::json!(["login", "image", "slow"]),
            ),
            ("trust:star-4", "trust", serde_json::json!(4)),
            ("trust:star-2", "trust", serde_json::json!(2)),
            ("trust:star-2", "trust", serde_json::Value::Null),
            ("hour:ask", "check_at", serde_json::json!("09:00")),
        ] {
            cx.update(|window, cx| {
                window.click(target, cx);
                window.render_frame(cx);
            });
            view.read_with(cx, |view, _| {
                assert_eq!(held(view, name), expected, "{target}")
            });
        }
        // A locked surface keeps its values.
        view.update(cx, |view, cx| view.set_disabled(true, cx));
        cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("order:rank:slow:up").is_none());
            assert!(window.try_find("kind:all").is_none());
            window.click("trust:star-1", cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(held(view, "trust"), serde_json::Value::Null);
        });
    }

    #[gpui_kit::test]
    fn typing_an_amount_sets_a_number(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        let limit = view.read_with(cx, |view, _| field(view, "limit"));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.enter(part(view, "limit"), serde_json::Value::Null, window, cx);
            });
            window.render_frame(cx);
        });
        let mut typed = |text: &str| {
            cx.update(|window, cx| {
                limit.focus(window, cx);
                window.input(text, cx);
                window.render_frame(cx);
            });
            let shown = match &limit {
                Field::Number(state) => state.read_with(cx, |state, _| state.value()),
                _ => panic!("not a number"),
            };
            (
                view.read_with(cx, |view, _| held(view, "limit")),
                shown.to_string(),
            )
        };
        assert_eq!(typed("1"), (serde_json::json!(1), "1".into()));
        // What is half typed stays as it is.
        assert_eq!(typed("."), (serde_json::json!(1), "1.".into()));
        assert_eq!(typed("5"), (serde_json::json!(1.5), "1.5".into()));
    }

    #[gpui_kit::test]
    fn a_day_and_its_time_are_chosen_with_the_keys(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        let day = view.read_with(cx, |view, _| field(view, "day"));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let start = serde_json::json!("2026-12-24T09:00");
                view.enter(part(view, "day"), start, window, cx);
            });
            window.render_frame(cx);
            day.focus(window, cx);
        });
        for (keys, expected) in [
            ("enter", "2026-12-24T09:00"),
            ("down right", "2027-01-01T09:00"),
            // The time comes next, and Enter there closes the calendar.
            ("enter up", "2027-01-01T10:00"),
            ("enter", "2027-01-01T10:00"),
        ] {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            let start = view.read_with(cx, |view, _| held(view, "start"));
            assert!(
                start.as_str().unwrap().starts_with(expected),
                "{keys}: {start}"
            );
        }
        let Field::Moment(state) = &day else {
            panic!("not a day")
        };
        cx.update(|window, cx| {
            assert!(gpui_kit::Focusable::focus_handle(state, cx).is_focused(window))
        });
    }

    #[gpui_kit::test]
    fn a_colour_is_chosen_with_the_keys_or_by_its_code(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        let color = view.read_with(cx, |view, _| field(view, "look"));
        let Field::Color(state) = &color else {
            panic!("not a colour")
        };
        let press = |keys: &str, cx: &mut VisualTestContext| {
            for key in keys.split(' ') {
                cx.update(|window, cx| {
                    window.render_frame(cx);
                    window.press(key, cx);
                    window.render_frame(cx);
                });
                cx.run_until_parked();
            }
        };
        let look = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| held(view, "color"));
        cx.update(|window, cx| color.focus(window, cx));
        press("enter enter", cx);
        assert_eq!(look(cx), "#e5484d", "the first one offered");
        cx.update(|window, cx| {
            assert!(gpui_kit::Focusable::focus_handle(state, cx).is_focused(window));
        });
        press("enter", cx);
        cx.update(|window, cx| {
            // The offered colours, the three sliders, then the code.
            while !state.read(cx).is_in_code(window, cx) {
                window.focus_next(cx);
                window.render_frame(cx);
            }
        });
        press("cmd-a", cx);
        cx.update(|window, cx| window.input("#30A46", cx));
        cx.run_until_parked();
        assert_eq!(look(cx), "#e5484d", "only begun");
        click("done", cx);
        assert!(is_drawn("done", cx), "an unusable code is not passed over");
        cx.update(|window, cx| window.input("C", cx));
        cx.run_until_parked();
        assert_eq!(look(cx), "#30a46c");
        click("done", cx);
        assert!(!is_drawn("done", cx));
    }

    #[gpui_kit::test]
    fn a_moment_can_be_kept_or_cleared(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        let day = view.read_with(cx, |view, _| field(view, "day"));
        let open = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                day.focus(window, cx);
                window.render_frame(cx);
                window.press("enter", cx);
            });
            cx.run_until_parked();
            assert!(is_drawn("days", cx));
        };
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let noon = serde_json::json!("2026-12-24T12:00");
                view.enter(part(view, "day"), noon, window, cx);
            });
        });
        open(cx);
        click("done", cx);
        assert!(!is_drawn("days", cx));
        assert_ne!(view.read_with(cx, |view, _| held(view, "start")), "");
        open(cx);
        click("clear", cx);
        assert!(!is_drawn("days", cx));
        assert_eq!(view.read_with(cx, |view, _| held(view, "start")), "");
    }

    #[gpui_kit::test]
    fn past_folds_lie_open_and_can_be_closed(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        view.update(cx, |view, cx| {
            view.set_disabled(true, cx);
            view.unfold();
            view.unfold();
            let surface = view.surface.clone();
            let surface = surface.borrow();
            let folds = surface.nodes().into_iter();
            let folds = folds.filter(|node| surface::kind(node) == Some("Collapsible"));
            let folds: Vec<_> = folds.collect();
            assert!(!folds.is_empty());
            for fold in folds {
                assert!(view.is_open(fold));
                view.turn(fold.id);
                assert!(!view.is_open(fold));
            }
        });
    }

    #[gpui_kit::test]
    fn a_hue_shows_also_when_no_colour_was_held(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        let color = view.read_with(cx, |view, _| field(view, "look"));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.enter(part(view, "look"), serde_json::json!(""), window, cx);
            });
            window.render_frame(cx);
            color.focus(window, cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.render_frame(cx);
            // Past the offered colours, to the hue.
            for _ in 0..4 {
                window.focus_next(cx);
            }
            window.press("right", cx);
        });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |view, _| held(view, "color")), "#ff0400");
    }

    #[gpui_kit::test]
    fn inputs_show_what_the_surface_holds(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                for (component, value) in [
                    ("share", serde_json::json!(35)),
                    ("limit", serde_json::json!(7)),
                    ("day", serde_json::json!("2026-12-24T15:30")),
                    ("look", serde_json::json!("#30a46c")),
                    ("owner", serde_json::json!(["docs"])),
                    ("terms_field", serde_json::json!("오류 3건")),
                ] {
                    view.enter(part(view, component), value, window, cx);
                }
                view.enter(part(view, "hour"), serde_json::json!("18:05"), window, cx);
            });
            window.render_frame(cx);
        });
        view.read_with(cx, |view, cx| {
            for component in [
                "share",
                "limit",
                "day",
                "hour",
                "look",
                "owner",
                "terms_field",
            ] {
                match field(view, component) {
                    Field::Slider(state) => assert_eq!(state.read(cx).value().end(), 35.),
                    Field::Number(state) => assert_eq!(state.read(cx).value(), "7"),
                    Field::Moment(state) => assert_eq!(
                        state.read(cx).held(),
                        Some(jiff::civil::date(2026, 12, 24).at(15, 30, 0, 0))
                    ),
                    Field::Time(state) => {
                        assert_eq!(state.read(cx).time(), jiff::civil::time(18, 5, 0, 0));
                    }
                    Field::Color(state) => assert_eq!(state.read(cx).held(), Some("#30a46c")),
                    Field::Menu(state, _) => {
                        assert_eq!(state.read(cx).selected_values(), ["docs"]);
                    }
                    Field::Lines(state) => assert_eq!(state.read(cx).value(), "오류 3건"),
                    Field::Line(_) => panic!("{component} is one line"),
                }
            }
        });
        // Bringing them in line is no change by the person.
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(held(view, "share"), serde_json::json!(35));
            assert_eq!(held(view, "color"), serde_json::json!("#30a46c"));
        });
    }

    #[gpui_kit::test]
    fn showing_the_inputs_touches_nothing(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        cx.run_until_parked();
        view.read_with(cx, |view, _| assert!(!view.surface.borrow().is_touched()));
    }

    #[gpui_kit::test]
    fn a_missing_part_is_shown_inside_a_fold_and_a_dialog(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let inside = part(view, "terms_field");
                view.lead_to(inside, window, cx);
                assert_eq!(view.dialogs, [part(view, "terms")]);
                assert!(view.over(cx).is_some() && view.dialog_scroll().is_some());
                assert!(view.close_top(window, cx));
                assert!(!view.close_top(window, cx) && view.over(cx).is_none());

                let fold = part(view, "changes");
                let is_open =
                    |view: &SurfaceView| view.is_open(view.surface.borrow().node(fold).unwrap());
                assert!(!is_open(view));
                let inside = part(view, "change_list");
                view.lead_to(inside, window, cx);
                assert!(is_open(view) && view.dialogs.is_empty());
                view.lead_to(inside, window, cx);
                assert!(is_open(view), "it stays open");
            });
        });
    }

    #[gpui_kit::test]
    fn a_dialog_opens_and_a_fold_turns_by_a_click(cx: &mut TestAppContext) {
        let (view, cx) = show_parts(cx);
        cx.update(|window, cx| {
            window.click("terms:open", cx);
            window.click("changes:fold", cx);
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.dialogs, [part(view, "terms")]);
            assert!(view.turned.contains(&part(view, "changes")));
        });
        cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("changes:fold", cx);
        });
        view.read_with(cx, |view, _| assert!(view.turned.is_empty()));
    }
}

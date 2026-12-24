//! The interactive part of a message: an A2UI v1.0 surface.
//!
//! A body carries its text as usual, and may add one fenced `a2ui` block. The
//! block is data. It names components this app draws, and runs nothing.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use a2ui_catalog_basic::BasicOptions;
use a2ui_runtime::{
    ActionScope, CatalogSet, Clock, FixedClock, FunctionRegistry, MessageProcessor, Node, NodeId,
    NodeState, Pointer, Prop, StateLimits,
};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};

use crate::domain::figure::Figure;
use crate::domain::parts;
use crate::domain::values;

const FENCE: &str = "```a2ui";

/// Bounds what is drawn. A kilobyte that names the same children over and over
/// can expand to every node the runtime allows by default, 100 000.
const MAX_NODES: usize = 2_000;
/// How often tables, charts and structures are drawn in one message. Each
/// takes far longer than another part.
const MAX_FIGURES: usize = 20;

/// What a button answers.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The answer for a person or an agent reading the mail.
    pub text: String,
    /// What the message for a program says, when the text does not say it
    /// already. The sender writes both, and they can differ.
    pub data: Option<String>,
    /// The A2UI message for a program.
    message: Value,
}

/// The mail that answers with `choice`, with the person's own `words`, or with
/// both. What a reader needs comes first: pager shows an agent only the
/// beginning of a long message.
pub fn answer(choice: Option<&Choice>, words: &str) -> String {
    let block = choice.map(|choice| format!("{FENCE}\n{}\n```", choice.message));
    let parts = [readable(choice, words), block.unwrap_or_default()];
    join(parts.iter().map(String::as_str))
}

/// The part of [`answer`] that is written for a reader.
pub fn readable(choice: Option<&Choice>, words: &str) -> String {
    let text = choice.map(|choice| choice.text.as_str());
    join([text.unwrap_or_default(), words.trim()])
}

fn join<'a>(parts: impl IntoIterator<Item = &'a str>) -> String {
    let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
    parts.join("\n\n")
}

/// Splits `body` into its text and the content of its first `a2ui` block.
pub fn split_body(body: &str) -> (String, Option<String>) {
    let lines: Vec<&str> = body.lines().collect();
    let block = lines
        .iter()
        .position(|line| line.trim_end() == FENCE)
        .and_then(|open| {
            let length = lines[open + 1..]
                .iter()
                .position(|line| line.trim_end() == "```")?;
            Some((open, open + 1 + length))
        });
    match block {
        Some((open, close)) => {
            let text = [&lines[..open], &lines[close + 1..]].concat().join("\n");
            (
                text.trim().to_owned(),
                Some(lines[open + 1..close].join("\n")),
            )
        }
        None => (body.trim().to_owned(), None),
    }
}

/// One message's surface. Each has its own processor, so a message cannot
/// reach the surface of another.
pub struct Surface {
    processor: MessageProcessor,
    id: String,
    touched: bool,
    /// What is there to be read, by the id of its part.
    figures: HashMap<String, Arc<Figure>>,
}

impl Surface {
    /// Reads the messages of an `a2ui` block: one, or an array of them, that
    /// create one surface.
    pub fn parse(block: &str) -> Result<Self> {
        let mut messages = match serde_json::from_str(block).context("JSON이 아닙니다")? {
            Value::Array(messages) => messages,
            message => vec![message],
        };
        messages.iter_mut().for_each(values::complete_limits);
        let mut catalogs = CatalogSet::new();
        let is_named = |message: &Value| message["createSurface"]["catalogId"] == parts::CATALOG_ID;
        // Compiling a catalog takes many times longer than reading a message.
        let mut functions = FunctionRegistry::new();
        a2ui_catalog_basic::functions(&mut functions, BasicOptions::default())?;
        catalogs.insert(if messages.iter().any(is_named) {
            let catalog = parts::catalog()?;
            parts::bind_functions(&catalog, &mut functions)?;
            catalog
        } else {
            a2ui_catalog_basic::fresh_catalog()?
        })?;
        let mut processor = MessageProcessor::new(catalogs, Arc::new(SystemClock))
            .with_nodes(true)
            .with_functions(functions)
            .with_state_limits(StateLimits::default().with_max_nodes(MAX_NODES))
            .with_agent_routing(false);

        let outcome = processor.handle_batch(&Value::Array(messages))?;
        let mut created = outcome.changes.created_surfaces.into_iter();
        let (Some(id), None) = (created.next(), created.next()) else {
            bail!("화면은 메일마다 하나여야 합니다");
        };
        if processor.root(&id).is_none() {
            bail!("화면에 root가 없습니다");
        }
        let mut surface = Self {
            processor,
            id,
            touched: false,
            figures: HashMap::new(),
        };
        surface.figures = surface.read_figures()?;
        surface.settle();
        Ok(surface)
    }

    /// Their values are written out in the message, so they stay as they are.
    fn read_figures(&self) -> Result<HashMap<String, Arc<Figure>>> {
        let mut figures = HashMap::new();
        let mut drawn = 0;
        let sent = self.processor.surface(&self.id);
        for node in self.nodes() {
            if figures.contains_key(&node.component_id) {
                drawn += 1;
                continue;
            }
            let part = sent.and_then(|sent| sent.component(&node.component_id));
            let part = part.map(|part| Value::Object(part.clone()));
            if let Some(figure) = part.as_ref().and_then(Figure::read) {
                figures.insert(node.component_id.clone(), Arc::new(figure?));
                drawn += 1;
            }
        }
        ensure!(
            drawn <= MAX_FIGURES,
            "표와 그래프와 구조도는 메일마다 {MAX_FIGURES}개까지 그립니다"
        );
        Ok(figures)
    }

    /// The table, chart or structure that `node` shows.
    pub fn figure(&self, node: &Node) -> Option<&Arc<Figure>> {
        self.figures.get(&node.component_id)
    }

    /// Writes what the inputs show where the data holds something they cannot
    /// show, so that an answer never holds more than the person sees.
    fn settle(&mut self) {
        let shown = self.nodes().into_iter();
        let shown = shown.filter_map(|node| Some((node.id, values::settled(node)?)));
        for (input, value) in shown.collect::<Vec<_>>() {
            // A value that is written out in the message cannot be changed.
            let _ = self.processor.write(&self.id, input, "value", value);
        }
    }

    pub fn root(&self) -> Option<NodeId> {
        self.processor.root(&self.id)
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.processor.node(&self.id, id)
    }

    /// Every node on the surface, parents first.
    pub fn nodes(&self) -> Vec<&Node> {
        self.root().map_or(Vec::new(), |root| self.below(root))
    }

    /// `node` and every node inside it, parents first.
    pub fn below(&self, node: NodeId) -> Vec<&Node> {
        let mut nodes = Vec::new();
        let mut next = vec![node];
        while let Some(id) = next.pop() {
            if let Some(node) = self.node(id) {
                nodes.push(node);
                for (_, prop) in &node.props {
                    collect_children(prop, &mut next);
                }
            }
        }
        nodes
    }

    /// Stores what the person entered in the property `value` of `node`.
    pub fn enter(&mut self, node: NodeId, value: Value) -> Result<()> {
        self.processor.write(&self.id, node, "value", value)?;
        self.touched = true;
        Ok(())
    }

    /// What the surface holds, without what a field hid while it was typed.
    pub fn data(&self) -> Option<Value> {
        let mut data = self.processor.surface(&self.id)?.data_model().clone();
        for node in self.nodes() {
            if kind(node) == Some("TextField")
                && text(node, "variant") == "obscured"
                && let Some(path) = written_to(node)
            {
                // Fails for a path that holds nothing.
                let _ = data.delete(path);
            }
        }
        data.get(&Pointer::root()).cloned()
    }

    /// What the data holds at `path`, seen from `node`.
    pub fn read(&self, path: &str, node: &Node) -> Option<&Value> {
        if path.is_empty() {
            return None;
        }
        let path = Pointer::parse(&absolute(path, node)).ok()?;
        self.processor.surface(&self.id)?.data_model().get(&path)
    }

    /// Puts back what [`Self::data`] returned.
    pub fn restore(&mut self, data: &Value) -> Result<()> {
        let update = json!([{"version": "1.0",
            "updateDataModel": {"surfaceId": self.id, "value": data}}]);
        self.processor.handle_batch(&update)?;
        Ok(())
    }

    /// The input that `button` waits for: the one a failed check reads, or
    /// else the first empty one.
    pub fn awaited(&self, button: NodeId) -> Option<NodeId> {
        if let Some((input, _)) = self.refused(button) {
            return Some(input);
        }
        let button = self.node(button).filter(|node| is_blocked(node))?;
        let failed = &button.validation.as_ref()?.errors;
        let sent = self.processor.surface(&self.id)?;
        let checks = sent.component(&button.component_id)?.get("checks");
        let mut paths = Vec::new();
        for check in checks.and_then(Value::as_array).into_iter().flatten() {
            let message = check["message"].as_str().unwrap_or_default();
            if failed.iter().any(|failed| failed == message) {
                collect_paths(&check["condition"], &mut paths);
            }
        }
        let nodes = self.nodes();
        let inputs = || nodes.iter().filter(|node| is_input(node));
        let read = |node: &&&Node| {
            let path = written_to(node).map(ToString::to_string);
            path.is_some_and(|path| paths.iter().any(|read| path == absolute(read, button)))
        };
        let named = inputs().find(read);
        named
            .or_else(|| inputs().find(|node| is_empty(node)))
            .map(|node| node.id)
    }

    /// The input whose value keeps `button` from answering, and why: the
    /// answer would hold it, and it is outside the sender's limits.
    pub fn refused(&self, button: NodeId) -> Option<(NodeId, String)> {
        let button = self.node(button)?;
        let sent = self.processor.surface(&self.id)?;
        let action = sent.component(&button.component_id)?.get("action")?;
        let mut paths = Vec::new();
        collect_paths(action, &mut paths);
        let paths: Vec<String> = paths.iter().map(|path| absolute(path, button)).collect();
        let action = action.to_string();
        let holds = |input: &Node| {
            let Some(path) = written_to(input).map(ToString::to_string) else {
                return false;
            };
            let relative = path.strip_prefix(&absolute("", button)).unwrap_or(&path);
            paths.iter().any(|read| is_within(&path, read))
                || is_quoted(&action, &path)
                || is_quoted(&action, relative)
        };
        let nodes = self.nodes().into_iter();
        nodes.filter(|node| is_input(node)).find_map(|input| {
            let why = values::refusal(input).filter(|_| holds(input))?;
            Some((input.id, format!("{}: {why}", text(input, "label"))))
        })
    }

    /// Whether `below` is `node` or lies inside it.
    pub fn contains(&self, node: NodeId, below: NodeId) -> bool {
        self.below(node).iter().any(|node| node.id == below)
    }

    /// Every text on the surface, for finding the message.
    pub fn texts(&self) -> Vec<String> {
        let nodes = self.nodes();
        let texts = nodes.iter().flat_map(|node| {
            let options = entries(node, "options")
                .into_iter()
                .map(|option| field_text(option, "label"));
            [text(node, "title"), text(node, "text"), text(node, "label")]
                .into_iter()
                .chain(options)
        });
        let figures = self.figures.values().flat_map(|figure| figure.texts());
        texts
            .chain(figures)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Whether the person changed anything. Until then an answer holds what
    /// the sender filled in.
    pub fn is_touched(&self) -> bool {
        self.touched
    }

    /// Whether the person can enter or choose something.
    pub fn has_inputs(&self) -> bool {
        self.nodes().into_iter().any(is_input)
    }

    /// Whether every input is still empty.
    pub fn is_blank(&self) -> bool {
        let mut inputs = self.nodes().into_iter().filter(|node| is_input(node));
        inputs.all(values::is_blank)
    }

    /// The buttons whose press is an answer. A button can also run a function,
    /// such as opening a link, or open the dialog it is the trigger of.
    pub fn answering_buttons(&self) -> Vec<NodeId> {
        let answers = |node: &&Node| {
            kind(node) == Some("Button")
                && matches!(
                    node.prop("action"),
                    Some(Prop::Action(action)) if action.get("event").is_some()
                )
        };
        let nodes = self.nodes();
        let triggers = nodes.iter().filter_map(|node| child(node, "trigger"));
        let triggers: Vec<NodeId> = triggers.collect();
        nodes
            .iter()
            .filter(|node| answers(node))
            .map(|node| node.id)
            .filter(|id| !triggers.iter().any(|trigger| self.contains(*trigger, *id)))
            .collect()
    }

    /// The first text on the surface.
    pub fn first_text(&self) -> Option<String> {
        let nodes = self.nodes();
        let mut texts = nodes
            .iter()
            .filter(|node| kind(node) == Some("Text"))
            .map(|node| text(node, "text").trim());
        texts.find(|text| !text.is_empty()).map(str::to_owned)
    }

    /// What pressing the button `node` answers now. Nothing is sent and the
    /// surface stays as it is.
    pub fn choice(&mut self, node: NodeId) -> Result<Choice> {
        let node = self.node(node).context("버튼이 사라졌습니다")?;
        if is_blocked(node) {
            let failed = node.validation.iter().flat_map(|checks| &checks.errors);
            let mut missing = failed.map(|message| message.trim());
            bail!(
                "{}",
                missing
                    .find(|message| !message.is_empty())
                    .unwrap_or("아직 채우지 않은 항목이 있습니다")
            );
        }
        if let Some((_, why)) = self.refused(node.id) {
            bail!("{why}");
        }
        let Some(Prop::Action(action)) = node.prop("action") else {
            bail!("버튼에 동작이 없습니다");
        };
        let (component, action) = (node.component_id.clone(), action.clone());
        let scope = ActionScope::new(node.data_path.clone(), None);
        let said = self.said(node);
        let outcome = self
            .processor
            .gesture(&self.id, &component, &action, scope)?;
        if let Some(error) = outcome.errors.into_iter().next() {
            return Err(error.into());
        }
        let sent = outcome
            .outbound
            .iter()
            .map(|message| message.to_json())
            .find(|message| message.get("action").is_some())
            .context("답장을 보내는 버튼이 아닙니다")?;
        Ok(choice(sent, &said))
    }

    /// The names and the words of the inputs whose values the answer of
    /// `button` holds, by their names in the answer.
    fn said(&self, button: &Node) -> Said {
        let sent = self.processor.surface(&self.id);
        let action = sent.and_then(|sent| sent.component(&button.component_id)?.get("action"));
        let held = action.and_then(|action| action["event"]["context"].as_object());
        let inputs = self.nodes().into_iter().filter(|node| is_input(node));
        let inputs = inputs.filter_map(|input| Some((written_to(input)?.to_string(), input)));
        let inputs: Vec<(String, &Node)> = inputs.collect();
        let held = held.into_iter().flatten();
        let said = held.filter_map(|(name, value)| {
            let path = absolute(value.get("@path")?.as_str()?, button);
            let (_, input) = inputs.iter().find(|(written, _)| *written == path)?;
            let label = text(input, "label").trim();
            let label = if label.is_empty() { name } else { label };
            Some((name.clone(), (label.to_owned(), values::words(input))))
        });
        said.collect()
    }
}

/// The label and the words of an input, by the name of its value in an answer.
type Said = HashMap<String, (String, String)>;

/// Puts the action in `message` into words.
fn choice(message: Value, said: &Said) -> Choice {
    let action = &message["action"];
    let text = match action["userMessage"].as_str() {
        Some(text) if !text.trim().is_empty() => text.trim().to_owned(),
        _ => described(action, said),
    };
    let data = Some(described(action, said)).filter(|data| *data != text);
    Choice {
        text,
        data,
        message,
    }
}

/// The name and the values of `action`, as its inputs show them. An empty
/// input is left out.
fn described(action: &Value, said: &Said) -> String {
    let context = action["context"].as_object().into_iter().flatten();
    let values = context.filter_map(|(key, value)| match said.get(key) {
        Some((_, words)) if words.is_empty() => None,
        Some((label, words)) => Some(format!("{label}: {words}")),
        None => Some(format!("{key}: {}", plain(value))),
    });
    let values: Vec<String> = values.collect();
    let name = action["name"].as_str().unwrap_or_default();
    format!("[{name}] {}", values.join(", ")).trim().to_owned()
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
        value => value.to_string(),
    }
}

fn collect_children(prop: &Prop, out: &mut Vec<NodeId>) {
    match prop {
        Prop::Node(id) => out.push(*id),
        Prop::Nodes(ids) => out.extend(ids.iter().rev()),
        Prop::List(items) => items
            .iter()
            .rev()
            .for_each(|item| collect_children(item, out)),
        Prop::Object(fields) => fields
            .iter()
            .for_each(|(_, field)| collect_children(field, out)),
        Prop::Plain(_) | Prop::Binding { .. } | Prop::Action(_) => {}
    }
}

/// The data paths `condition` reads.
fn collect_paths(condition: &Value, out: &mut Vec<String>) {
    match condition {
        Value::Object(fields) => {
            if let Some(path) = fields.get("@path").and_then(Value::as_str) {
                out.push(path.to_owned());
            }
            fields.values().for_each(|field| collect_paths(field, out));
        }
        Value::Array(items) => items.iter().for_each(|item| collect_paths(item, out)),
        _ => {}
    }
}

/// `path` from the root of the data. Without a slash it starts at the data of
/// `node`.
fn absolute(path: &str, node: &Node) -> String {
    match path.strip_prefix('/') {
        Some(_) => path.to_owned(),
        None => format!("{}/{path}", node.data_path).replace("//", "/"),
    }
}

/// Whether what `read` names includes `path`.
fn is_within(path: &str, read: &str) -> bool {
    let rest = path.strip_prefix(read.trim_end_matches('/'));
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether a sentence in `action` quotes the value at `path`, as in `${/name}`.
fn is_quoted(action: &str, path: &str) -> bool {
    let goes_on = |rest: &str| {
        let next = rest.chars().next();
        next.is_some_and(|next| next.is_alphanumeric() || "_-".contains(next))
    };
    let mut quotes = action.split("${").skip(1);
    quotes.any(|quote| quote.strip_prefix(path).is_some_and(|rest| !goes_on(rest)))
}

pub fn is_input(node: &Node) -> bool {
    matches!(
        kind(node),
        Some(
            "TextField"
                | "ChoicePicker"
                | "CheckBox"
                | "Slider"
                | "DateTimeInput"
                | "Switch"
                | "Rating"
                | "Number"
                | "Rank"
                | "ColorPicker"
        )
    )
}

/// Whether the input `node` holds nothing yet. A switch that is off is an
/// answer.
fn is_empty(node: &Node) -> bool {
    if kind(node) == Some("Switch") {
        return false;
    }
    match value(node, "value") {
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::Bool(on)) => !on,
        Some(Value::Null) | None => true,
        Some(_) => false,
    }
}

/// Where what the person enters in `node` goes.
fn written_to(node: &Node) -> Option<&Pointer> {
    match node.prop("value") {
        Some(Prop::Binding { write, .. }) => write.as_ref(),
        _ => None,
    }
}

/// Whether a check on `node` failed.
pub fn is_blocked(node: &Node) -> bool {
    node.validation
        .as_ref()
        .is_some_and(|checks| !checks.is_valid)
}

/// The address the button `node` opens, when that is what it does.
pub fn link(node: &Node) -> Option<&str> {
    let Some(Prop::Action(action)) = node.prop("action") else {
        return None;
    };
    let call = &action["functionCall"];
    (call["@call"] == "openUrl")
        .then(|| call["args"]["url"].as_str())
        .flatten()
}

/// Whether `node` is a component this app can draw.
pub fn kind(node: &Node) -> Option<&str> {
    match node.state {
        NodeState::Resolved => node.kind.as_deref(),
        _ => None,
    }
}

/// The one child in property `name`.
pub fn child(node: &Node, name: &str) -> Option<NodeId> {
    match node.prop(name) {
        Some(Prop::Node(child)) => Some(*child),
        _ => None,
    }
}

/// The value of property `name`, whether written out or read from the data.
pub fn value<'a>(node: &'a Node, name: &str) -> Option<&'a Value> {
    value_of(node.prop(name)?)
}

fn value_of(prop: &Prop) -> Option<&Value> {
    match prop {
        Prop::Plain(value) | Prop::Binding { value, .. } => Some(value),
        _ => None,
    }
}

pub fn text<'a>(node: &'a Node, name: &str) -> &'a str {
    value(node, name)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The entries of the list property `name`, as their named fields.
pub fn entries<'a>(node: &'a Node, name: &str) -> Vec<&'a [(String, Prop)]> {
    match node.prop(name) {
        Some(Prop::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Prop::Object(fields) => Some(fields.as_slice()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

pub fn field<'a>(entry: &'a [(String, Prop)], name: &str) -> Option<&'a Prop> {
    entry
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, prop)| prop)
}

pub fn field_text<'a>(entry: &'a [(String, Prop)], name: &str) -> &'a str {
    field(entry, name)
        .and_then(value_of)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The options a ChoicePicker has selected.
pub fn selected(node: &Node) -> Vec<&str> {
    let values = value(node, "value").and_then(Value::as_array);
    values
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// What a ChoicePicker holds once `option` is clicked.
pub fn after_choosing(node: &Node, option: &str) -> Value {
    if text(node, "variant") != "multipleSelection" {
        return json!([option]);
    }
    let mut chosen = selected(node);
    let before = chosen.len();
    chosen.retain(|value| *value != option);
    if chosen.len() == before {
        chosen.push(option);
    }
    json!(chosen)
}

#[derive(Debug)]
struct SystemClock;

impl Clock for SystemClock {
    fn now_iso8601(&self) -> String {
        FixedClock::new(self.now_ms()).now_iso8601()
    }

    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as u64)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const COMPARE: &str = include_str!("../../examples/compare.json");
    /// Holds every input and every part that opens.
    pub const PARTS: &str = include_str!("../../examples/parts.json");

    /// Holds a table, both charts and a structure.
    pub const FIGURES: &str = include_str!("../../examples/figures.json");

    pub fn chosen(text: &str) -> Choice {
        Choice {
            text: text.into(),
            data: Some("[test]".into()),
            message: json!({"action": {"name": "test"}}),
        }
    }

    pub fn find(surface: &Surface, component: &str) -> NodeId {
        let nodes = surface.nodes();
        let node = nodes.iter().find(|node| node.component_id == component);
        node.unwrap_or_else(|| panic!("no component {component}"))
            .id
    }

    fn action(answer: &str) -> Value {
        let block = split_body(answer).1.expect("an action block");
        serde_json::from_str::<Value>(&block).unwrap()["action"].clone()
    }

    #[test]
    fn splits_the_text_from_the_surface() {
        let body = "배포할까요?\n```a2ui\n{\"a\":1}\n```\n감사합니다";
        let (text, block) = split_body(body);
        assert_eq!(text, "배포할까요?\n감사합니다");
        assert_eq!(block.as_deref(), Some("{\"a\":1}"));
    }

    #[test]
    fn leaves_a_body_without_a_whole_block_alone() {
        for body in ["그냥 글", "```json\n{}\n```", "끝이 없음\n```a2ui\n{}"] {
            assert_eq!(split_body(body), (body.to_owned(), None));
        }
    }

    #[test]
    fn answers_with_what_was_chosen_and_typed() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let (pick, note) = (find(&surface, "pick"), find(&surface, "note"));
        assert!(surface.has_inputs() && !surface.is_touched());
        surface.enter(pick, json!(["b"])).unwrap();
        assert!(surface.is_touched());
        surface.enter(note, json!("여백이 더 좋아요")).unwrap();

        let choice = surface.choice(find(&surface, "send")).unwrap();
        let answer = answer(Some(&choice), " 배지는 빼 주세요\n");
        assert!(
            answer.starts_with(
                "시안 b 선택. 메모: 여백이 더 좋아요\n\n배지는 빼 주세요\n\n```a2ui\n"
            ),
            "{answer}"
        );
        let action = action(&answer);
        assert_eq!(action["name"], "choose");
        assert_eq!(
            action["context"],
            json!({"choice": ["b"], "note": "여백이 더 좋아요"})
        );
    }

    fn figures(part: &Value) -> Result<Surface> {
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": parts::CATALOG_ID, "components": [part]}});
        Surface::parse(&block.to_string())
    }

    #[test]
    fn a_figure_is_read_with_the_message_and_found_by_its_words() {
        let mut part = json!({"id": "root", "component": "Structure", "label": "구조",
            "layers": [{"name": "앱", "parts": [{"id": "a", "name": "받은 메일", "file": "inbox.rs"}]}]});
        let surface = figures(&part).unwrap();
        let root = surface.node(surface.root().unwrap()).unwrap();
        assert!(matches!(
            surface.figure(root).map(AsRef::as_ref),
            Some(Figure::Structure(_))
        ));
        assert!(!surface.has_inputs());
        for word in ["구조", "받은 메일", "inbox.rs"] {
            assert!(surface.texts().iter().any(|text| text == word), "{word}");
        }

        part["links"] = json!([{"from": "a", "to": "gone"}]);
        let error = figures(&part).err().map(|error| format!("{error:#}"));
        assert!(error.is_some_and(|error| error.contains("‘gone’")));
        part["links"] = json!({"@path": "/links"});
        assert!(figures(&part).is_err(), "values are written out");
    }

    #[test]
    fn a_figure_named_again_and_again_is_refused() {
        let named = |times: usize| {
            let block = json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": parts::CATALOG_ID, "components": [
                    {"id": "root", "component": "Column", "children": vec!["t"; times]},
                    {"id": "t", "component": "Table", "label": "표",
                        "columns": [{"label": "수"}], "rows": [["1"]]}]}});
            Surface::parse(&block.to_string())
        };
        assert!(named(MAX_FIGURES).is_ok());
        assert!(named(MAX_FIGURES + 1).is_err());
    }

    #[test]
    fn holds_again_what_was_chosen() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let (pick, note) = (find(&surface, "pick"), find(&surface, "note"));
        surface.enter(pick, json!(["b"])).unwrap();
        surface.enter(note, json!("여백")).unwrap();
        let data = surface.data().unwrap();
        assert_eq!(data, json!({"pick": ["b"], "note": "여백"}));

        let mut later = Surface::parse(COMPARE).unwrap();
        later.restore(&data).unwrap();
        assert_eq!(selected(later.node(find(&later, "pick")).unwrap()), ["b"]);
        assert_eq!(
            text(later.node(find(&later, "note")).unwrap(), "value"),
            "여백"
        );
        assert_eq!(later.root(), surface.root(), "the same surface");
    }

    fn required(path: &str) -> Value {
        json!({"@call": "required", "args": {"value": {"@path": path}}})
    }

    /// A field for a secret, one for a name, and a button that waits for
    /// `condition`.
    fn form(condition: &Value) -> Surface {
        let field = |id: &str, variant: &str| {
            json!({"id": id, "component": "TextField", "label": id, "variant": variant,
                "value": {"@path": format!("/{id}")}})
        };
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "dataModel": {"secret": "", "name": ""},
            "components": [
                {"id": "root", "component": "Column", "children": ["box", "go"]},
                {"id": "box", "component": "Column", "children": ["secret", "name"]},
                field("secret", "obscured"), field("name", "shortText"),
                {"id": "text", "component": "Text", "text": "가기"},
                {"id": "go", "component": "Button", "child": "text",
                    "checks": [{"condition": condition, "message": "이름을 적어 주세요"}],
                    "action": {"event": {"name": "go"}}}]}});
        Surface::parse(&block.to_string()).unwrap()
    }

    #[test]
    fn a_hidden_field_is_left_out_of_what_is_kept() {
        let mut surface = form(&required("/name"));
        for id in ["secret", "name"] {
            surface.enter(find(&surface, id), json!("1234")).unwrap();
        }
        assert_eq!(surface.data(), Some(json!({"name": "1234"})));
    }

    #[test]
    fn a_blocked_button_names_the_part_it_waits_for() {
        let both = json!({"@call": "and", "args": {"values": [true, required("/name")]}});
        // A path without a slash is relative to the data of the button.
        for condition in [required("name"), both] {
            let surface = form(&condition);
            let name = find(&surface, "name");
            assert_eq!(surface.awaited(find(&surface, "go")), Some(name));
        }

        let mut surface = form(&required("/name"));
        let (go, name) = (find(&surface, "go"), find(&surface, "name"));
        assert_eq!(surface.awaited(go), Some(name), "not the first empty one");
        assert!(surface.contains(find(&surface, "box"), name));
        assert!(!surface.contains(go, name));
        surface.enter(name, json!("가")).unwrap();
        assert_eq!(surface.awaited(go), None);
        assert_eq!(surface.texts(), ["secret", "name", "가기"]);
    }

    #[test]
    fn a_button_that_waits_for_something_else_names_the_first_empty_part() {
        let mut surface = form(&required("/elsewhere"));
        let go = find(&surface, "go");
        for id in ["secret", "name"] {
            let part = find(&surface, id);
            assert_eq!(surface.awaited(go), Some(part));
            surface.enter(part, json!("가")).unwrap();
        }
        assert_eq!(surface.awaited(go), None);
    }

    #[test]
    fn a_button_waits_for_its_checks() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let send = find(&surface, "send");
        assert!(is_blocked(surface.node(send).unwrap()));
        let missing = surface.choice(send).unwrap_err().to_string();
        assert_eq!(missing, "시안을 골라 주세요.", "in the sender's words");
        let pick = find(&surface, "pick");
        surface.enter(pick, json!(["a"])).unwrap();
        assert!(surface.choice(send).is_ok());
    }

    #[test]
    fn describes_an_action_that_has_no_message() {
        let sent = json!({"action": {"name": "go", "context": {"to": ["a", "b"], "n": 2}}});
        let sent = choice(sent, &Said::new());
        assert_eq!(sent.text, "[go] to: a, b, n: 2");
        assert_eq!(sent.data, None, "the text says it");
        let blank = json!({"action": {"name": "go", "userMessage": " "}});
        assert_eq!(choice(blank, &Said::new()).text, "[go]");
    }

    #[test]
    fn tells_what_a_program_reads_besides_the_text() {
        let sent = json!({"action":
            {"name": "deploy", "userMessage": "아니요", "context": {"approve": true}}});
        assert_eq!(
            choice(sent, &Said::new()).data.as_deref(),
            Some("[deploy] approve: true")
        );
    }

    #[test]
    fn an_answer_names_the_inputs_as_the_person_sees_them() {
        let bound = |path: &str| json!({ "@path": path });
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID,
            "dataModel": {"how": ["steps"], "undo": true, "why": ""},
            "components": [
                {"id": "root", "component": "Column", "children": ["how", "undo", "why", "go"]},
                {"id": "how", "component": "ChoicePicker", "label": "방법", "value": bound("/how"),
                    "options": [{"label": "단계로", "value": "steps"}]},
                {"id": "undo", "component": "Switch", "label": "되돌리기", "value": bound("/undo")},
                {"id": "why", "component": "TextField", "label": "이유", "value": bound("/why")},
                {"id": "go", "component": "Button", "child": "word", "action": {"event":
                    {"name": "plan", "context": {"how": bound("/how"), "undo": bound("/undo"),
                        "why": bound("/why"), "n": 2}}}},
                {"id": "word", "component": "Text", "text": "보내기"}]}});
        let mut surface = Surface::parse(&block.to_string()).unwrap();
        let choice = surface.choice(find(&surface, "go")).unwrap();
        for part in ["[plan] ", "방법: 단계로", "되돌리기: 켬", "n: 2"] {
            assert!(choice.text.contains(part), "{}", choice.text);
        }
        assert!(!choice.text.contains("이유"), "{}", choice.text);
        assert_eq!(choice.data, None);
        let action = action(&answer(Some(&choice), ""));
        assert_eq!(action["context"]["how"], json!(["steps"]), "for a program");
        assert_eq!(action["context"]["why"], "");
    }

    #[test]
    fn a_form_is_blank_until_something_is_in_it() {
        let form = |held: Value| {
            let block = json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID, "dataModel": held,
                "components": [
                    {"id": "root", "component": "Column", "children": ["on", "why"]},
                    {"id": "on", "component": "Switch", "label": "켜기", "value": {"@path": "/on"}},
                    {"id": "why", "component": "TextField", "label": "이유",
                        "value": {"@path": "/why"}}]}});
            Surface::parse(&block.to_string()).unwrap()
        };
        assert!(form(json!({"on": false, "why": ""})).is_blank());
        assert!(!form(json!({"on": true, "why": ""})).is_blank());
        assert!(!form(json!({"on": false, "why": "늦음"})).is_blank());
    }

    #[test]
    fn plain_words_are_the_whole_answer() {
        assert_eq!(answer(None, " 네\n"), "네");
        assert_eq!(answer(None, " "), "");
    }

    #[test]
    fn asking_what_a_button_answers_changes_nothing() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let (pick, send) = (find(&surface, "pick"), find(&surface, "send"));
        surface.enter(pick, json!(["a"])).unwrap();
        let before = format!("{:?}", surface.nodes());
        let first = surface.choice(send).unwrap();
        assert_eq!(surface.choice(send).unwrap().text, first.text);
        assert_eq!(format!("{:?}", surface.nodes()), before);
    }

    #[test]
    fn a_button_that_opens_a_link_is_not_an_answer() {
        let event = json!({"event": {"name": "go"}});
        let open =
            json!({"functionCall": {"@call": "openUrl", "args": {"url": "https://example.com"}}});
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [
                {"id": "root", "component": "Row", "children": ["link", "go"]},
                {"id": "link", "component": "Button", "child": "text", "action": open},
                {"id": "go", "component": "Button", "child": "text", "action": event},
                {"id": "text", "component": "Text", "text": "가기"}]}});
        let surface = Surface::parse(&block.to_string()).unwrap();
        assert_eq!(surface.answering_buttons(), [find(&surface, "go")]);
        let address = |id| link(surface.node(find(&surface, id)).unwrap());
        assert_eq!(address("link"), Some("https://example.com"));
        assert_eq!(address("go"), None);
        assert_eq!(surface.first_text().as_deref(), Some("가기"));
    }

    #[test]
    fn refuses_a_small_message_that_expands_without_end() {
        let mut components = vec![json!({"id": "n15", "component": "Text", "text": "x"})];
        for level in 0..15 {
            let id = if level == 0 {
                "root".into()
            } else {
                format!("n{level}")
            };
            let child = format!("n{}", level + 1);
            components.push(json!({"id": id, "component": "Column", "children": [child, child]}));
        }
        let block = json!({"version": "1.0", "createSurface": {"surfaceId": "s",
            "catalogId": a2ui_catalog_basic::CATALOG_ID, "components": components}});
        assert!(Surface::parse(&block.to_string()).is_err());
    }

    #[test]
    fn refuses_what_it_cannot_draw() {
        let create = |id: &str| {
            json!({"version": "1.0", "createSurface": {
            "surfaceId": id, "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [{"id": "root", "component": "Text", "text": "x"}]}})
        };
        assert!(Surface::parse(&create("a").to_string()).is_ok());
        for block in [
            "not json".to_owned(),
            "[]".to_owned(),
            json!({"version": "0.1", "createSurface": {"surfaceId": "a"}}).to_string(),
            json!([create("a"), create("b")]).to_string(),
        ] {
            assert!(Surface::parse(&block).is_err(), "{block}");
        }
    }

    #[test]
    fn the_parts_to_copy_from_the_guide_are_read() {
        let guide = include_str!("../../docs/sending-mail.md");
        let blocks = guide.split("```json\n").skip(1);
        let blocks = blocks.map(|block| block.split_once("```").unwrap().0);
        let blocks = blocks.map(|block| serde_json::from_str::<Vec<Value>>(block).unwrap());
        let mut parts: Vec<Value> = blocks.flatten().collect();
        assert!(parts.iter().any(|part| part["component"] == "Structure"));
        let shown: Vec<&str> = parts
            .iter()
            .filter_map(|part| part["id"].as_str())
            .filter(|id| !["note", "why", "ask", "ask_text"].contains(id))
            .collect();
        let root = json!({"id": "root", "component": "Column", "children": shown});
        parts.push(root);
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": crate::domain::parts::CATALOG_ID, "components": parts}});
        let surface = Surface::parse(&block.to_string()).unwrap();
        assert_eq!(surface.nodes().len(), parts.len());
        assert!(guide.contains(crate::domain::parts::CATALOG_ID));
    }

    #[test]
    fn an_order_left_alone_is_sent_as_it_is_shown() {
        let surface = Surface::parse(PARTS).unwrap();
        let data = surface.data().unwrap();
        assert_eq!(data["order"], json!(["slow", "login", "image"]));
        assert!(!surface.is_touched());
    }

    #[test]
    fn what_opens_a_dialog_is_not_an_answer() {
        let surface = Surface::parse(PARTS).unwrap();
        assert_eq!(surface.answering_buttons(), [find(&surface, "send")]);
    }

    #[test]
    fn an_answer_does_not_carry_a_value_outside_the_limits() {
        let mut surface = Surface::parse(PARTS).unwrap();
        let (kind, limit) = (find(&surface, "kind"), find(&surface, "limit"));
        let send = find(&surface, "send");
        surface.enter(kind, json!(["all"])).unwrap();
        surface.enter(limit, json!(51)).unwrap();
        assert_eq!(surface.awaited(send), Some(limit));
        let why = surface.choice(send).unwrap_err().to_string();
        assert_eq!(why, "허용할 오류: 0부터 50까지 넣을 수 있습니다");
        surface.enter(limit, json!(50)).unwrap();
        assert_eq!(surface.awaited(send), None);
        let sent = surface.choice(send).unwrap();
        assert_eq!(sent.text, "배포 방식 all, 처음 트래픽 10%, 허용 오류 50건");
    }

    #[test]
    fn only_a_button_that_sends_the_value_waits_for_it() {
        let refuses = |action: Value| {
            let block = json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": parts::CATALOG_ID,
                "dataModel": {"form": {"age": 200, "ages": 1}},
                "components": [
                    {"id": "root", "component": "Column", "children": ["age", "go"]},
                    {"id": "age", "component": "Number", "label": "나이", "max": 150,
                        "value": {"@path": "/form/age"}},
                    {"id": "text", "component": "Text", "text": "가기"},
                    {"id": "go", "component": "Button", "child": "text",
                        "action": {"event": action}}]}});
            let surface = Surface::parse(&block.to_string()).unwrap();
            surface.refused(find(&surface, "go")).is_some()
        };
        let holds = |path: &str| json!({"name": "go", "context": {"v": {"@path": path}}});
        let says = |text: &str| {
            json!({"name": "go", "userMessage":
                {"@call": "formatString", "args": {"value": text}}})
        };
        for action in [
            holds("/form/age"),
            holds("/form"),
            holds("/"),
            holds("form/age"),
            says("나이 ${/form/age}"),
            says("${form/age}살"),
        ] {
            assert!(refuses(action.clone()), "{action}");
        }
        for action in [
            json!({"name": "cancel"}),
            holds("/form/ages"),
            holds("/fo"),
            says("${/form/ages}"),
            says("나이 /form/age"),
        ] {
            assert!(!refuses(action.clone()), "{action}");
        }
    }

    #[test]
    fn an_answer_names_each_value_by_its_own_input() {
        let bound = |path: &str| json!({ "@path": path });
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": parts::CATALOG_ID,
            "dataModel": {"age": 30, "name": "가"},
            "components": [
                {"id": "root", "component": "Column", "children": ["age", "name", "go"]},
                {"id": "age", "component": "Number", "label": "나이", "value": bound("/age")},
                {"id": "name", "component": "TextField", "label": "이름",
                    "value": bound("/name")},
                {"id": "text", "component": "Text", "text": "가기"},
                {"id": "go", "component": "Button", "child": "text", "action": {"event":
                    {"name": "go", "context": {"a": bound("/age"), "b": bound("/name")}}}}]}});
        let mut surface = Surface::parse(&block.to_string()).unwrap();
        let sent = surface.choice(find(&surface, "go")).unwrap();
        assert_eq!(sent.text, "[go] 나이: 30, 이름: 가");
    }

    #[test]
    fn a_switch_that_is_off_is_no_missing_answer() {
        let surface = |part: &str| {
            let block = json!({"version": "1.0", "createSurface": {
                "surfaceId": "s", "catalogId": parts::CATALOG_ID,
                "dataModel": {"on": false, "name": ""},
                "components": [
                    {"id": "root", "component": "Column", "children": ["on", "name", "go"]},
                    {"id": "on", "component": part, "label": "켜기", "value": {"@path": "/on"}},
                    {"id": "name", "component": "TextField", "label": "이름",
                        "value": {"@path": "/name"}},
                    {"id": "text", "component": "Text", "text": "가기"},
                    {"id": "go", "component": "Button", "child": "text",
                        "checks": [{"condition": required("/elsewhere"), "message": "아직"}],
                        "action": {"event": {"name": "go"}}}]}});
            Surface::parse(&block.to_string()).unwrap()
        };
        let awaited = |surface: Surface| {
            let part = surface.awaited(find(&surface, "go")).unwrap();
            surface.node(part).unwrap().component_id.clone()
        };
        assert_eq!(awaited(surface("Switch")), "name");
        assert_eq!(awaited(surface("CheckBox")), "on");
    }

    #[test]
    fn toggles_one_option_of_many() {
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [{"id": "root", "component": "ChoicePicker",
                "variant": "multipleSelection", "value": {"@path": "/v"},
                "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "b"}]}],
            "dataModel": {"v": ["a"]}}});
        let mut surface = Surface::parse(&block.to_string()).unwrap();
        let root = surface.root().unwrap();
        for (option, held) in [("b", json!(["a", "b"])), ("a", json!(["b"]))] {
            let next = after_choosing(surface.node(root).unwrap(), option);
            assert_eq!(next, held);
            surface.enter(root, next).unwrap();
        }
    }
}

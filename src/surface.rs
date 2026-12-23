//! The interactive part of a message: an A2UI v1.0 surface.
//!
//! A body carries its text as usual, and may add one fenced `a2ui` block. The
//! block is data. It names components this app draws, and runs nothing.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use a2ui_catalog_basic::BasicOptions;
use a2ui_runtime::{
    ActionScope, CatalogSet, Clock, FixedClock, FunctionRegistry, MessageProcessor, Node, NodeId,
    NodeState, Pointer, Prop, StateLimits,
};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

const FENCE: &str = "```a2ui";

/// Bounds what is drawn. A kilobyte that names the same children over and over
/// can expand to every node the runtime allows by default, 100 000.
const MAX_NODES: usize = 2_000;

/// What a button answers.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// The answer for a person or an agent reading the mail.
    pub text: String,
    /// The A2UI message for a program.
    message: Value,
}

impl Choice {
    /// What the message for a program says, when the text does not say it
    /// already. The sender writes both, and they can differ.
    pub fn data(&self) -> Option<String> {
        let data = described(&self.message["action"]);
        (data != self.text).then_some(data)
    }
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
}

impl Surface {
    /// Reads the messages of an `a2ui` block: one, or an array of them, that
    /// create one surface.
    pub fn parse(block: &str) -> Result<Self> {
        let messages = match serde_json::from_str(block).context("JSON이 아닙니다")? {
            Value::Array(messages) => messages,
            message => vec![message],
        };
        let mut catalogs = CatalogSet::new();
        catalogs.insert(a2ui_catalog_basic::fresh_catalog()?)?;
        let mut functions = FunctionRegistry::new();
        a2ui_catalog_basic::functions(&mut functions, BasicOptions::default())?;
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
        Ok(Self {
            processor,
            id,
            touched: false,
        })
    }

    pub fn root(&self) -> Option<NodeId> {
        self.processor.root(&self.id)
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.processor.node(&self.id, id)
    }

    /// Every node on the surface, parents first.
    pub fn nodes(&self) -> Vec<&Node> {
        let mut nodes = Vec::new();
        let mut next: Vec<NodeId> = self.root().into_iter().collect();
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
            // A path without a slash is relative to the button's own data.
            path.is_some_and(|path| {
                paths.iter().any(|read| match read.strip_prefix('/') {
                    Some(_) => path == *read,
                    None => path == format!("{}/{read}", button.data_path).replace("//", "/"),
                })
            })
        };
        let named = inputs().find(read);
        named
            .or_else(|| inputs().find(|node| is_empty(node)))
            .map(|node| node.id)
    }

    /// Whether `below` is `node` or lies inside it.
    pub fn contains(&self, node: NodeId, below: NodeId) -> bool {
        let mut next = vec![node];
        while let Some(id) = next.pop() {
            if id == below {
                return true;
            }
            for (_, prop) in self.node(id).into_iter().flat_map(|node| &node.props) {
                collect_children(prop, &mut next);
            }
        }
        false
    }

    /// Every text on the surface, for finding the message.
    pub fn texts(&self) -> Vec<String> {
        let nodes = self.nodes();
        let texts = nodes.iter().flat_map(|node| {
            let options = entries(node, "options")
                .into_iter()
                .map(|option| field_text(option, "label"));
            [text(node, "text"), text(node, "label")]
                .into_iter()
                .chain(options)
        });
        texts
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

    /// Whether the message has a part this app does not draw.
    pub fn has_undrawn(&self) -> bool {
        self.nodes()
            .iter()
            .any(|node| kind(node).is_none_or(|kind| undrawn(kind).is_some()))
    }

    /// The buttons whose press is an answer. A button can also run a function,
    /// such as opening a link.
    pub fn answering_buttons(&self) -> Vec<NodeId> {
        let answers = |node: &&Node| {
            kind(node) == Some("Button")
                && matches!(
                    node.prop("action"),
                    Some(Prop::Action(action)) if action.get("event").is_some()
                )
        };
        let nodes = self.nodes();
        nodes
            .iter()
            .filter(|node| answers(node))
            .map(|node| node.id)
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
        let Some(Prop::Action(action)) = node.prop("action") else {
            bail!("버튼에 동작이 없습니다");
        };
        let (component, action) = (node.component_id.clone(), action.clone());
        let scope = ActionScope::new(node.data_path.clone(), None);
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
        Ok(choice(sent))
    }
}

/// Puts the action in `message` into words.
fn choice(message: Value) -> Choice {
    let action = &message["action"];
    let text = match action["userMessage"].as_str() {
        Some(text) if !text.trim().is_empty() => text.trim().to_owned(),
        _ => described(action),
    };
    Choice { text, message }
}

/// The name and the values of `action`.
fn described(action: &Value) -> String {
    let context = action["context"].as_object().into_iter().flatten();
    let values: Vec<String> = context
        .map(|(key, value)| format!("{key}: {}", plain(value)))
        .collect();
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

fn is_input(node: &Node) -> bool {
    matches!(kind(node), Some("TextField" | "ChoicePicker" | "CheckBox"))
}

/// Whether the input `node` holds nothing yet.
fn is_empty(node: &Node) -> bool {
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

/// The name of a component of the catalog that this app does not draw.
pub fn undrawn(kind: &str) -> Option<&str> {
    match kind {
        "Text" | "Column" | "Row" | "Card" | "Divider" | "Tabs" | "Image" | "ChoicePicker"
        | "CheckBox" | "TextField" | "Button" => None,
        "Slider" => Some("슬라이더"),
        "DateTimeInput" => Some("날짜와 시간 입력"),
        "List" => Some("목록"),
        "Modal" => Some("대화 상자"),
        "Icon" => Some("아이콘"),
        "Video" => Some("동영상"),
        "AudioPlayer" => Some("소리"),
        other => Some(other),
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

    pub const COMPARE: &str = include_str!("../examples/compare.json");

    pub fn chosen(text: &str) -> Choice {
        Choice {
            text: text.into(),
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
        let sent = choice(sent);
        assert_eq!(sent.text, "[go] to: a, b, n: 2");
        assert_eq!(sent.data(), None, "the text says it");
        let blank = json!({"action": {"name": "go", "userMessage": " "}});
        assert_eq!(choice(blank).text, "[go]");
    }

    #[test]
    fn tells_what_a_program_reads_besides_the_text() {
        let sent = json!({"action":
            {"name": "deploy", "userMessage": "아니요", "context": {"approve": true}}});
        assert_eq!(
            choice(sent).data().as_deref(),
            Some("[deploy] approve: true")
        );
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
    fn tells_when_a_part_is_not_drawn() {
        assert!(!Surface::parse(COMPARE).unwrap().has_undrawn());
        let block = json!({"version": "1.0", "createSurface": {
            "surfaceId": "s", "catalogId": a2ui_catalog_basic::CATALOG_ID,
            "components": [
                {"id": "root", "component": "Column", "children": ["text", "slider"]},
                {"id": "text", "component": "Text", "text": "세기"},
                {"id": "slider", "component": "Slider", "value": 3, "min": 0, "max": 9}]}});
        let surface = Surface::parse(&block.to_string()).unwrap();
        assert!(surface.has_undrawn() && !surface.has_inputs());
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

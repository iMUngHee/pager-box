//! The interactive part of a message: an A2UI v1.0 surface.
//!
//! A body carries its text as usual, and may add one fenced `a2ui` block. The
//! block is data. It names components this app draws, and runs nothing.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use a2ui_catalog_basic::BasicOptions;
use a2ui_runtime::{
    ActionScope, CatalogSet, Clock, FixedClock, FunctionRegistry, MessageProcessor, Node, NodeId,
    NodeState, Prop, StateLimits,
};
use anyhow::{Context as _, Result, bail};
use serde_json::{Value, json};

const FENCE: &str = "```a2ui";

/// Bounds what is drawn. A kilobyte that names the same children over and over
/// can expand to every node the runtime allows by default, 100 000.
const MAX_NODES: usize = 2_000;

/// What pressing a button sends.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub body: String,
    /// The same for every press that means the same. The body is not: it holds
    /// the time of the press.
    pub meaning: String,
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
        Ok(Self { processor, id })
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
        Ok(())
    }

    /// Presses the button `node`.
    pub fn press(&mut self, node: NodeId) -> Result<Answer> {
        let node = self.node(node).context("버튼이 사라졌습니다")?;
        if is_blocked(node) {
            bail!("아직 채우지 않은 항목이 있습니다");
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
        Ok(answer(&sent))
    }
}

/// The text of an answer first, for a person or an agent reading the mail, and
/// then the action itself.
fn answer(message: &Value) -> Answer {
    let action = &message["action"];
    let text = match action["userMessage"].as_str() {
        Some(text) if !text.trim().is_empty() => text.to_owned(),
        _ => {
            let context = action["context"].as_object().into_iter().flatten();
            let values: Vec<String> = context
                .map(|(key, value)| format!("{key}: {}", plain(value)))
                .collect();
            let name = action["name"].as_str().unwrap_or_default();
            format!("[{name}] {}", values.join(", ")).trim().to_owned()
        }
    };
    let mut timeless = action.clone();
    if let Some(fields) = timeless.as_object_mut() {
        fields.remove("timestamp");
    }
    Answer {
        body: format!("{text}\n\n{FENCE}\n{message}\n```"),
        meaning: timeless.to_string(),
    }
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

/// Whether a check on `node` failed.
pub fn is_blocked(node: &Node) -> bool {
    node.validation
        .as_ref()
        .is_some_and(|checks| !checks.is_valid)
}

/// Whether `node` is a component this app can draw.
pub fn kind(node: &Node) -> Option<&str> {
    match node.state {
        NodeState::Resolved => node.kind.as_deref(),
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

    pub const COMPARE: &str = include_str!("../examples/compare.json");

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
        surface.enter(pick, json!(["b"])).unwrap();
        surface.enter(note, json!("여백이 더 좋아요")).unwrap();

        let answer = surface.press(find(&surface, "send")).unwrap().body;
        assert!(
            answer.starts_with("시안 b 선택. 메모: 여백이 더 좋아요\n"),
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
    fn a_button_waits_for_its_checks() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let send = find(&surface, "send");
        assert!(is_blocked(surface.node(send).unwrap()));
        assert!(surface.press(send).is_err());
        let pick = find(&surface, "pick");
        surface.enter(pick, json!(["a"])).unwrap();
        assert!(surface.press(send).is_ok());
    }

    #[test]
    fn describes_an_action_that_has_no_message() {
        let sent = json!({"action": {"name": "go", "context": {"to": ["a", "b"], "n": 2}}});
        assert!(
            answer(&sent).body.starts_with("[go] to: a, b, n: 2\n"),
            "{}",
            answer(&sent).body
        );
        let blank = json!({"action": {"name": "go", "userMessage": " "}});
        assert!(answer(&blank).body.starts_with("[go]\n"));
    }

    #[test]
    fn two_presses_mean_the_same_until_the_choice_changes() {
        let mut surface = Surface::parse(COMPARE).unwrap();
        let (pick, send) = (find(&surface, "pick"), find(&surface, "send"));
        surface.enter(pick, json!(["a"])).unwrap();
        let first = surface.press(send).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let again = surface.press(send).unwrap();
        assert_ne!(first.body, again.body);
        assert_eq!(first.meaning, again.meaning);
        surface.enter(pick, json!(["b"])).unwrap();
        assert_ne!(surface.press(send).unwrap().meaning, first.meaning);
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

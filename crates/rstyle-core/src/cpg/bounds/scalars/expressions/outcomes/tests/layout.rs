//! Source text for a body's tree, and the span each of its nodes has there.
use super::contract;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HEAD: &str = "body top() ";

/// The document with its function `top` written out as its tree says.
pub(in super::super) fn laid_out(doc: Value) -> Value {
    let function = &doc["unit"]["functions"][1];
    let nodes = function["nodes"].as_array().unwrap();
    let mut writer = Writer {
        nodes: nodes
            .iter()
            .map(|node| (node["id"].as_str().unwrap(), node))
            .collect(),
        text: HEAD.to_owned(),
        spans: BTreeMap::new(),
    };
    writer.write(function["root"].as_str().unwrap());
    let (text, spans) = (writer.text, writer.spans);
    with_spans(doc, text, &spans)
}

/// The document with `body` as the text of `top`. Each part is a node and what it's written
/// as there, where that first occurs.
pub(in super::super) fn placed(doc: Value, body: &str, parts: &[(&str, &str)]) -> Value {
    let text = format!("{HEAD}{body}");
    let spans = parts.iter().map(|(id, part)| {
        let start = text
            .find(part)
            .unwrap_or_else(|| panic!("{part} in {text}"));
        ((*id).to_owned(), (start, start + part.len()))
    });
    let spans = spans.collect();
    with_spans(doc, text, &spans)
}

type Spans = BTreeMap<String, (usize, usize)>;

fn with_spans(mut doc: Value, text: String, spans: &Spans) -> Value {
    let file = doc["unit"]["files"][0]["id"].clone();
    let span = |(start, end)| json!({"file":file,"start":start,"end":end});
    let function = &mut doc["unit"]["functions"][1];
    function["span"] = span((0, text.len()));
    function["signature"]["span"] = span((0, HEAD.trim_end().len()));
    for node in function["nodes"].as_array_mut().unwrap() {
        if let Some(place) = spans.get(node["id"].as_str().unwrap()) {
            node["span"] = span(*place);
        }
    }
    doc["unit"]["files"][0]["content"] = json!(text);
    doc
}

struct Writer<'d> {
    nodes: BTreeMap<&'d str, &'d Value>,
    text: String,
    spans: Spans,
}

impl Writer<'_> {
    fn write(&mut self, id: &str) {
        let node = self.nodes[id];
        let children: Vec<_> = node["children"].as_array().unwrap().iter().collect();
        let children: Vec<_> = children.iter().map(|id| id.as_str().unwrap()).collect();
        for modifier in node["modifiers"].as_array().into_iter().flatten() {
            self.text += &format!("{} ", modifier.as_str().unwrap());
        }
        let start = self.text.len();
        let start = start - modifiers(node);
        let (before, between, after) = around(node, id);
        self.text += &before;
        for (at, child) in children.iter().enumerate() {
            if at == 1 && node["kind"] == "local_declaration" && children.len() == 3 {
                self.text += ": ";
            } else if at > 0 {
                self.text += &between;
            }
            self.write(child);
        }
        self.text += &after;
        self.spans.insert(id.to_owned(), (start, self.text.len()));
    }
}

fn modifiers(node: &Value) -> usize {
    let names = node["modifiers"].as_array().into_iter().flatten();
    names.map(|name| name.as_str().unwrap().len() + 1).sum()
}

/// What a node writes before, between and after its children.
fn around(node: &Value, id: &str) -> (String, String, String) {
    let parts = match node["kind"].as_str().unwrap() {
        "literal" => {
            // A sign would be an operator of its own.
            let value = node["value"]["value"].as_str().unwrap();
            return (value.replace('-', "minus"), String::new(), String::new());
        }
        "identifier" | "pattern_binding" => (id, "", ""),
        "block" => ("{ ", " ", " }"),
        "expression_statement" => ("", "", ";"),
        "local_declaration" => ("local ", " = ", ";"),
        "return" => ("leave ", "", ""),
        "cast" => ("", "", " to number"),
        "array" => ("[", ", ", "]"),
        "index_access" => ("", "[", "]"),
        "reference" => ("&", "", ""),
        "type_annotation" => ("[number]", "", ""),
        "call" if node["children"].as_array().unwrap().len() == 2 => ("", ".find(", ")"),
        "operator" => {
            let name = node["operator"].as_str().unwrap();
            let token = contract().in_order.get(name).cloned();
            let token = token.unwrap_or_else(|| name.to_owned());
            return if node["children"].as_array().unwrap().len() == 1 {
                (token, String::new(), String::new())
            } else {
                (String::new(), format!(" {token} "), String::new())
            };
        }
        kind => return (format!("{kind} ("), ", ".into(), ")".into()),
    };
    (parts.0.into(), parts.1.into(), parts.2.into())
}

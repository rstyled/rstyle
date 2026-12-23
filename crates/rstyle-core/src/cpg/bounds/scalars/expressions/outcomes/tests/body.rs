//! Bodies that make, borrow and read sequences, written node by node in the order the nodes are
//! evaluated.
use super::super::constants::{Elements, tests::found_in};
use super::{expression, flows, laid_out};
use serde_json::{Value, json};

#[derive(Clone)]
pub(in super::super) struct Body {
    doc: Value,
    order: Vec<String>,
}

const LIBRARY: &str = r#"{"id":"def:find","kind":"method","name":"find","stable_identity":"find",
    "scope":"library","standard":true,"operation":"example:view.find"}"#;

/// Numbers are signed bytes. A list has three of them.
fn types() -> Value {
    json!([
        {"id":"count","spelling":"count","kind":"integer","bits":64,"signed":false,
            "key":"example:count"},
        {"id":"list","spelling":"list","kind":"sequence","element":"type:u32","fixed":true,
            "length":3},
        {"id":"view","spelling":"view","kind":"sequence","element":"type:u32",
            "key":"example:view"},
        {"id":"list_borrow","spelling":"&list","kind":"reference","mode":"shared",
            "target":"list"},
        {"id":"view_borrow","spelling":"&view","kind":"reference","mode":"shared",
            "target":"view"},
        {"id":"number_borrow","spelling":"&number","kind":"reference","mode":"shared",
            "target":"type:u32"},
        {"id":"maybe","spelling":"maybe","kind":"sum","key":"example:maybe",
            "arguments":["number_borrow"]}
    ])
}

fn item<'v>(items: &'v mut Value, id: &str) -> &'v mut Value {
    let mut items = items.as_array_mut().unwrap().iter_mut();
    items.find(|item| item["id"] == id).unwrap()
}

impl Body {
    /// A body that holds nothing yet.
    pub fn new() -> Self {
        let mut doc = expression("add", 1, 2);
        let unit = &mut doc["unit"];
        let known = unit["types"].as_array_mut().unwrap();
        known.extend(types().as_array().unwrap().iter().cloned());
        let definitions = unit["definitions"].as_array_mut().unwrap();
        definitions.push(serde_json::from_str(LIBRARY).unwrap());
        for part in ["nodes", "symbols", "accesses", "refs", "places", "values"] {
            unit["functions"][1][part] = json!([]);
        }
        let order = Vec::new();
        Self { doc, order }
    }

    fn function(&mut self) -> &mut Value {
        &mut self.doc["unit"]["functions"][1]
    }

    /// The same body with one more fact of a kind.
    pub fn with(mut self, part: &str, fact: Value) -> Self {
        let facts = self.function()[part].as_array_mut();
        facts.unwrap().push(fact);
        self
    }

    /// A node the flow leaves out.
    pub fn beside(self, id: &str, (kind, ty): (&str, &str), children: &[&str]) -> Self {
        let node = json!({"id":id,"kind":kind,"type":ty,"children":children,
            "original_kind":kind,"provenance":{"origin":"source"}});
        self.with("nodes", node)
    }

    pub fn step(mut self, id: &str, what: (&str, &str), children: &[&str]) -> Self {
        self.order.push(id.to_owned());
        self.beside(id, what, children)
    }

    pub fn set(mut self, id: &str, field: &str, value: Value) -> Self {
        item(&mut self.function()["nodes"], id)[field] = value;
        self
    }

    pub fn set_type(mut self, id: &str, field: &str, value: Value) -> Self {
        item(&mut self.doc["unit"]["types"], id)[field] = value;
        self
    }

    pub fn set_library(mut self, field: &str, value: Value) -> Self {
        item(&mut self.doc["unit"]["definitions"], "def:find")[field] = value;
        self
    }

    /// Changes the body's first fact of a kind.
    pub fn set_first(mut self, part: &str, field: &str, value: Value) -> Self {
        self.function()[part][0][field] = value;
        self
    }

    pub fn literal(self, id: &str, ty: &str, n: i32) -> Self {
        let value = json!({"kind":"integer","value":n.to_string()});
        self.step(id, ("literal", ty), &[]).set(id, "value", value)
    }

    /// `[1, 2, 3]`
    pub fn list(self, id: &str) -> Self {
        let items = [1, 2, 3].map(|n| format!("{id}{n}"));
        let numbered = items.iter().zip(1..);
        let body = numbered.fold(self, |body, (item, n)| body.literal(item, "type:u32", n));
        let items = items.each_ref().map(String::as_str);
        body.step(id, ("array", "list"), &items)
    }

    /// Reads a name nothing is known of.
    pub fn name(self, id: &str, ty: &str) -> Self {
        self.step(id, ("identifier", ty), &[])
    }

    /// Reads the local `local`.
    pub fn read(self, id: &str, ty: &str, local: &str) -> Self {
        let target = json!({"kind":"symbol","id":format!("{local}.symbol")});
        self.name(id, ty).with(
            "refs",
            json!({"node":id,"status":"resolved","target":target}),
        )
    }

    /// Binds `init` to the local `name`, which has a written type.
    pub fn local(self, name: &str, ty: &str, init: &str) -> Self {
        let written = format!("{name}.type");
        self.beside(&written, ("type_annotation", ty), &[])
            .declared(name, ty, &[name, &written, init])
    }

    /// Declares the local `name` with these children, the first of which is its pattern.
    pub fn declared(self, name: &str, ty: &str, children: &[&str]) -> Self {
        let symbol = format!("{name}.symbol");
        let declared = json!({"id":symbol,"name":name,"kind":"local","scope":"fn:top",
            "node":name,"mutable":false,"type":ty});
        let write = json!({"node":name,"symbol":symbol,"mode":"write"});
        self.with("symbols", declared)
            .with("accesses", write)
            .step(
                &format!("{name}.declared"),
                ("local_declaration", ty),
                children,
            )
            .step(name, ("pattern_binding", ty), &[])
            .set(name, "binding_mode", json!("value"))
    }

    /// `x + y`
    pub fn sum(self, id: &str, operands: &[&str; 2]) -> Self {
        self.step(id, ("operator", "type:u32"), operands)
            .set(id, "operator", json!("add"))
    }

    /// `sequence[index]`
    pub fn index(self, id: &str, sequence: &str, index: &str) -> Self {
        self.step(id, ("index_access", "type:u32"), &[sequence, index])
    }

    /// `sequence.find(index)`
    pub fn find(self, id: &str, sequence: &str, index: &str) -> Self {
        let signature = json!({"parameters":["view_borrow","count"],"result":"maybe"});
        let called = json!({"node":id,"status":"resolved","dispatch":"method",
            "signature":signature,"calls_back":{"value":false,"reason":"it only compares"},
            "target":{"kind":"definition","id":"def:find"}});
        self.step(id, ("call", "maybe"), &[sequence, index])
            .with("refs", called)
    }

    pub fn block(self, id: &str, ty: &str, children: &[&str]) -> Self {
        self.step(id, ("block", ty), children)
    }

    /// A block that is evaluated while compiling.
    pub fn early(self, id: &str, ty: &str, children: &[&str]) -> Self {
        self.block(id, ty, children)
            .set(id, "modifiers", json!(["early"]))
    }

    /// The body as a document: a straight line through its steps, and the text of its tree.
    pub fn document(&self) -> Value {
        let order: Vec<_> = self.order.iter().map(String::as_str).collect();
        laid_out(flows(self.doc.clone(), &order))
    }

    /// The same body with a step left out of the flow.
    pub fn without_step(mut self, id: &str) -> Self {
        self.order.retain(|step| step != id);
        self
    }

    pub fn found(&self) -> Elements {
        found_in(&self.document(), "wrapping")
    }
}

/// The steps from an array to a borrow of a view of it.
pub(in super::super) fn from_list() -> Value {
    json!([{"kind":"auto_ref","mode":"shared","target":"list_borrow"},
        {"kind":"unsize","target":"view_borrow"}])
}

/// The steps from a borrow of an array to a borrow of a view of it.
pub(in super::super) fn from_borrow() -> Value {
    json!([{"kind":"auto_deref","target":"list"},
        {"kind":"auto_ref","mode":"shared","target":"list_borrow"},
        {"kind":"unsize","target":"view_borrow"}])
}

/// The steps from a borrow of a view to a new one.
pub(in super::super) fn from_view() -> Value {
    json!([{"kind":"auto_deref","target":"view"},
        {"kind":"auto_ref","mode":"shared","target":"view_borrow"}])
}

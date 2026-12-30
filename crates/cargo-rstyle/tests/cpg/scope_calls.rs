//! Ordinary capture and emission must agree on direct owner cleanup.
use super::{Value, captured_and_emitted, function, json, one_crate, parsed};

mod assignments;
mod fields;
mod kept;
mod matches;
mod packed;
mod parts;
mod patterns;
mod temporaries;

const CASES: &str = r#"
pub struct Mark(pub u16);
impl Drop for Mark { fn drop(&mut self) {} }
pub fn nested(_a: Mark, _b: Mark) {
    let _x = Mark(10);
    { let _y = Mark(20); };
    let _z = Mark(30);
}
pub fn early(_a: Mark, _b: Mark) {
    let _x = Mark(10);
    { let _y = Mark(20); let _z = Mark(30); return; };
}
pub fn mixed_exits(_a: Mark, _b: Mark) {
    { let _first = Mark(1); };
    let _outer = Mark(2);
    { let _last = Mark(3); return; };
}
pub fn parameters(_a: Mark, _b: Mark) {}
pub fn wildcard(_: Mark, _a: Mark) {}
pub fn annotated(_a: Mark) { let _b: Mark = Mark(1); }
pub fn generic<T>(_a: Mark) {}
pub unsafe fn unsafe_body(_a: Mark) {}
pub fn single(_a: Mark) { return; }
pub fn local_only() { let _l = Mark(42); }
pub fn deep(_a: Mark) {
    let _x = Mark(1);
    { let _y = Mark(2); { let _z = Mark(3); return; }; };
}
pub fn after_return(_a: Mark) {
    { let _b = Mark(1); return; };
    let _c = Mark(2);
}
pub fn unit_expr(_a: Mark) { return (); }
pub fn shadow(_v: Mark) { let _v = Mark(1); let _v = Mark(2); }
pub fn abort_late(_a: Mark) { let _b = Mark(1); drop(_b); }
pub fn alias(_a: Mark) { let _b = &_a; }
pub fn skipped(_a: Mark) { let _b = Mark(1); { let _c = Mark(3); }; drop(_a); }
pub fn temporary(_a: Mark) { Mark(10); }
pub fn ignored(_a: Mark) { let _ = Mark(20); }
pub fn moved(_a: Mark) { let _x = _a; }
pub fn explicit(_a: Mark) { drop(_a); }
pub fn branch(_a: Mark) { if true { return; } }
pub fn expression(_a: Mark) -> Mark { return _a; }
pub fn captured(_a: Mark) { let _f = move || drop(_a); }
pub struct Outer(pub Mark);
impl Drop for Outer { fn drop(&mut self) {} }
pub fn recursive(_o: Outer) {}
pub struct Other(pub u16);
impl Drop for Other { fn drop(&mut self) {} }
pub fn mixed(_a: Mark, _b: Other) {}
pub fn fake() -> Mark { Mark(1) }
pub fn indirect(_a: Mark) { let _x = fake(); }
use crate::Mark as Tag;
const MAKER: fn(u16) -> Mark = Mark;
fn factory(value: u16) -> Mark { Mark(value) }
pub fn renamed(_a: Mark) {
    { let _first = Mark(1); };
    let _last = crate::Tag(2);
}
pub fn pointer(_a: Mark) {
    { let _first = Mark(1); };
    let _last = MAKER(2);
}
pub fn wrapped(_a: Mark) {
    { let _first = Mark(1); };
    let _last = { Mark }(2);
}
pub fn ordinary(_a: Mark) {
    { let _first = Mark(1); };
    let _last = factory(2);
}
pub fn imported(_a: Mark) {
    { let _first = Mark(1); };
    use crate::Mark as Local;
    let _last = Local(2);
}
pub enum Choice { Number(u16) }
impl Drop for Choice { fn drop(&mut self) {} }
pub fn variant(_a: Choice) {}
pub struct Packet<T>(pub T);
impl<T> Drop for Packet<T> { fn drop(&mut self) {} }
pub fn specialized(_a: Packet<u16>) {}
"#;

fn find<'a>(list: &'a Value, field: &str, id: &Value) -> &'a Value {
    let mut found = list.as_array().unwrap().iter().filter(|v| &v[field] == id);
    let result = found.next().unwrap();
    assert!(found.next().is_none());
    result
}

fn target<'a>(body: &'a Value, node: &Value) -> &'a Value {
    let reference = find(&body["refs"], "node", &node["id"]);
    assert_eq!(reference["status"], "resolved");
    &reference["target"]
}

fn check_method(unit: &Value, body: &Value, call: &Value, callee: &Value) {
    let dispatch = find(&body["refs"], "node", &call["id"]);
    assert_eq!(dispatch["dispatch"], "static");
    let target = target(body, call);
    assert_eq!(target["kind"], "definition");
    let method = find(&unit["definitions"], "id", &target["id"]);
    let member = find(&unit["definitions"], "id", &method["implements"]);
    assert_eq!(member["stable_identity"], "core::ops::drop::Drop::drop");
    let callable = find(&unit["types"], "id", &callee["type"]);
    assert_eq!(callable["kind"], "function");
    assert_eq!(callable["definition"], method["id"]);
    assert_eq!(
        callable["parameters"],
        json!([method["callable"]["receiver"]])
    );
    assert_eq!(callable["result"], call["type"]);
}

fn owner<'a>(unit: &Value, body: &'a Value, call: &Value) -> &'a str {
    assert_eq!(call["provenance"]["origin"], "desugaring");
    assert_eq!(call["provenance"]["construct"], "scope");
    let callee = find(&body["nodes"], "id", &call["children"][0]);
    let read = find(&body["nodes"], "id", &call["children"][1]);
    check_method(unit, body, call, callee);
    assert_eq!(read["kind"], "identifier");
    assert_eq!(read["children"], json!([]));
    let who = target(body, read);
    assert_eq!(who["kind"], "symbol");
    let symbol = find(&body["symbols"], "id", &who["id"]);
    let definition = target(body, callee);
    assert_eq!(definition, target(body, call));
    let method = find(&unit["definitions"], "id", &definition["id"]);
    assert_eq!(method["kind"], "method");
    assert_eq!(method["callable"]["owner_type"], symbol["type"]);
    assert_eq!(symbol["mutable"], false);
    assert_eq!(read["type"], symbol["type"]);
    let adjustment = json!({
        "kind":"auto_ref", "mode":"exclusive", "target":method["callable"]["receiver"]
    });
    assert_eq!(read["adjustments"], json!([adjustment]));
    assert_eq!(method["callable"]["result"], call["type"]);
    let access = find(&body["accesses"], "node", &read["id"]);
    assert_eq!(access["symbol"], symbol["id"]);
    assert_eq!(access["mode"], "read_write");
    symbol["name"].as_str().unwrap()
}

fn order<'a>(unit: &Value, body: &'a Value, returning: bool) -> Vec<&'a str> {
    let edges = &body["cfg"]["edges"];
    let exit = &body["cfg"]["exits"][0]["id"];
    let mut at = &body["cfg"]["entry"];
    let mut ordered = Vec::new();
    for _ in edges.as_array().unwrap() {
        let edge = find(edges, "source", at);
        at = &edge["target"];
        if at == exit {
            assert_eq!(edge["kind"], if returning { "return" } else { "normal" });
            break;
        }
        let node = find(&body["nodes"], "id", at);
        if node["kind"] == "call" && node["synthetic"] == true {
            ordered.push(owner(unit, body, node));
        }
    }
    assert_eq!(at, exit);
    assert_eq!(body["places"], json!([]));
    let anchor = if returning {
        find(&body["nodes"], "kind", &json!("return"))
    } else {
        find(&body["nodes"], "id", &body["root"])
    };
    let children = anchor["children"].as_array().unwrap();
    let last = find(&body["nodes"], "id", children.last().unwrap());
    let kind = if returning {
        "call"
    } else {
        "expression_statement"
    };
    assert_eq!(last["kind"], kind);
    assert_eq!(last["provenance"]["call_site"], anchor["span"]);
    ordered
}

fn constructor_paths(unit: &Value, documents: &[Value]) {
    let renamed = function(documents, "renamed");
    assert_eq!(order(unit, renamed, false), ["_first", "_last", "_a"]);
    let nodes = &renamed["nodes"];
    let root = find(nodes, "id", &renamed["root"]);
    let first = find(nodes, "id", &root["children"][0]);
    let block = find(nodes, "id", &first["children"][0]);
    assert_eq!(block["kind"], "block");
    let close = find(nodes, "id", &block["children"][1]);
    let call = find(nodes, "id", &close["children"][0]);
    assert_eq!(call["provenance"]["call_site"], block["span"]);
    assert_eq!(owner(unit, renamed, call), "_first");

    // Each rejected suffix follows a completed inner scope. Even that
    // earlier owner must be left untouched if the whole plan cannot be proved.
    for name in ["pointer", "wrapped", "ordinary", "imported"] {
        let body = function(documents, name);
        let root = body["root"].as_str().unwrap();
        let scopes = &body["extensions"]["rust:node-observations"][root]["drop_scopes"];
        let bindings = scopes["bindings"].as_object().unwrap();
        assert_eq!(bindings.len(), 3, "{name}");
        assert!(bindings.values().all(Value::is_number), "{name}");
        let nodes = body["nodes"].as_array().unwrap();
        let calls = nodes.iter().filter(|n| n["kind"] == "call");
        assert_eq!(calls.count(), 2, "{name}");
    }
}

fn excluded(documents: &[Value]) {
    let skipped = [
        "ignored",
        "explicit",
        "branch",
        "expression",
        "captured",
        "indirect",
        "abort_late",
        "skipped",
        "annotated",
        "generic",
        "unsafe_body",
        "after_return",
        "variant",
        "specialized",
        "pointer",
        "wrapped",
        "ordinary",
        "imported",
        "unit_expr",
    ];
    for name in skipped {
        let body = function(documents, name);
        let nodes = body["nodes"].as_array().unwrap();
        assert!(
            nodes
                .iter()
                .all(|n| n["provenance"]["construct"] != "scope"),
            "{name}"
        );
    }
}

#[test]
fn scope_calls_match_each_live_receiver_and_normal_or_return_exit() {
    let dir = one_crate(CASES);
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        let caps = &documents[0]["coverage"]["capabilities"];
        assert_eq!(caps["implicit-calls"]["status"], "unsupported");
        let normal = order(unit, function(&documents, "nested"), false);
        assert_eq!(normal, ["_y", "_z", "_x", "_b", "_a"]);
        let early = order(unit, function(&documents, "early"), true);
        assert_eq!(early, ["_z", "_y", "_x", "_b", "_a"]);
        let mixed = order(unit, function(&documents, "mixed_exits"), true);
        assert_eq!(mixed, ["_first", "_last", "_outer", "_b", "_a"]);
        let args = order(unit, function(&documents, "parameters"), false);
        assert_eq!(args, ["_b", "_a"]);
        let single = order(unit, function(&documents, "single"), true);
        assert_eq!(single, ["_a"]);
        let local = order(unit, function(&documents, "local_only"), false);
        assert_eq!(local, ["_l"]);
        let deep = order(unit, function(&documents, "deep"), true);
        assert_eq!(deep, ["_z", "_y", "_x", "_a"]);
        let moved = order(unit, function(&documents, "moved"), false);
        assert_eq!(moved, ["_x"]);
        let alias = order(unit, function(&documents, "alias"), false);
        assert_eq!(alias, ["_a"]);
        shadowed(unit, function(&documents, "shadow"));
        constructor_paths(unit, &documents);
        fields::owners_of_any_type(unit, &documents);
        excluded(&documents);
    }
}

fn shadowed(unit: &Value, body: &Value) {
    assert_eq!(order(unit, body, false), ["_v", "_v", "_v"]);
    let root = find(&body["nodes"], "id", &body["root"]);
    let children = root["children"].as_array().unwrap();
    let symbols = body["symbols"].as_array().unwrap();
    let mut expected: Vec<_> = symbols.iter().collect();
    expected.sort_by_key(|s| s["declared"]["start"].as_u64().unwrap());
    for (stmt, symbol) in children[2..].iter().zip(expected.into_iter().rev()) {
        let wrapper = find(&body["nodes"], "id", stmt);
        let call = find(&body["nodes"], "id", &wrapper["children"][0]);
        let read = find(&body["nodes"], "id", &call["children"][1]);
        assert_eq!(target(body, read)["id"], symbol["id"]);
    }
}

#[test]
fn missing_local_identities_cancel_the_entire_body_but_leave_parameter_evidence() {
    let dir = one_crate(CASES);
    let cargo = dir.path().join(".cargo");
    std::fs::create_dir_all(&cargo).unwrap();
    std::fs::write(
        cargo.join("config.toml"),
        "[build]\nrustflags=['-Zmir-strip-debuginfo=all-locals']\n",
    )
    .unwrap();
    let (_, captured, emitted) = captured_and_emitted(dir.path());
    for documents in [parsed(&captured), parsed(&emitted)] {
        let unit = &documents[0]["unit"];
        let args = order(unit, function(&documents, "parameters"), false);
        assert_eq!(args, ["_b", "_a"]);
        for name in ["nested", "early", "mixed_exits", "local_only", "shadow"] {
            let body = function(&documents, name);
            let root = body["root"].as_str().unwrap();
            let observation = &body["extensions"]["rust:node-observations"][root];
            assert!(observation["drop_scopes"]["bindings"].is_object());
            let nodes = body["nodes"].as_array().unwrap();
            assert!(
                nodes
                    .iter()
                    .all(|n| n["provenance"]["construct"] != "scope")
            );
        }
    }
}

//! Neutral graph. One branch stores to a scalar. The other skips the store.

use crate::cpg::flow::{Derived, derive};
use crate::cpg::model::{Coverage, Function, Unit};
use crate::cpg::tree::Tables;
use crate::runtime_bounds::contracts::Contracts;
use serde_json::{Value, json};

pub(super) const PROFILE: &str = r#"
schema = "rstyle.library-contracts/1"
namespace = "example"
[pure_expressions]
producer = { name = "frontend", versions = ["1"] }
types = ["example:flag"]
operators = []
casts = []
local_bindings = true
[pure_expressions.local_initialization]
declaration = "explicit_value"
types = { "example:flag" = { kind = "bool" } }
[pure_expressions.structured_control]
modifiers = ["constant"]
bottom_coercion = "example:never"
while_lowering = "loop"
"#;

pub(super) fn node(id: &str, kind: &str, children: &[&str], ty: &str) -> Value {
    json!({"id":id,"kind":kind,"original_kind":kind,"children":children,
        "type":ty,"provenance":{"origin":"source"}})
}

fn nodes(seed: bool) -> Vec<Value> {
    let mut bind = node("bind", "pattern_binding", &[], "flag");
    bind["binding_mode"] = json!("value");
    let mut value = node("value", "literal", &[], "flag");
    value["value"] = json!({"kind":"bool","value":"true"});
    let mut nodes = vec![
        bind,
        node("decl", "local_declaration", &["bind"], "flag"),
        node("test", "identifier", &[], "flag"),
        value,
        node("target", "identifier", &[], "flag"),
        node("store", "assignment", &["target", "value"], "unit"),
        node("stmt", "expression_statement", &["store"], "unit"),
        node("then", "block", &["stmt"], "unit"),
        node("branch", "if", &["test", "then"], "unit"),
        node("join", "expression_statement", &["branch"], "unit"),
        node("read", "identifier", &[], "flag"),
        node("root", "block", &["decl", "join", "read"], "flag"),
    ];
    if seed {
        let mut init = node("seed", "literal", &[], "flag");
        init["value"] = json!({"kind":"bool","value":"false"});
        nodes.push(init);
        nodes[1]["children"] = json!(["bind", "seed"]);
    }
    nodes
}

fn edges(seed: bool) -> Vec<Value> {
    let mut path = vec![
        ("entry", "normal", "decl"),
        ("decl", "normal", "bind"),
        ("bind", "normal", "test"),
        ("test", "true", "value"),
        ("test", "false", "branch"),
        ("value", "normal", "target"),
        ("target", "normal", "store"),
        ("store", "normal", "stmt"),
        ("stmt", "normal", "then"),
        ("then", "normal", "branch"),
        ("branch", "normal", "join"),
        ("join", "normal", "read"),
        ("read", "normal", "root"),
        ("root", "normal", "exit"),
    ];
    if seed {
        path[0].2 = "seed";
        path.push(("seed", "normal", "decl"));
    }
    path.into_iter().enumerate().map(|(i, (from, kind, to))| {
        json!({"id":i.to_string(), "source":from, "kind":kind, "target":to})
    }).collect()
}

pub(super) fn example(seed: bool) -> Value {
    let span = json!({"file":"file","start":0,"end":100});
    let uses = [("test", "guard"), ("target", "local"), ("read", "local")];
    let refs: Vec<_> = uses.iter().map(|(node, symbol)| {
        json!({"node":node,"status":"resolved","target":{"kind":"symbol","id":symbol}})
    }).collect();
    json!({
        "id":"function","name":"function","definition":"definition","span":span,
        "signature":{"span":span,"parameters":[
            {"symbol":"guard","bindings":["guard"],"type":"flag","position":0}
        ],"generics":[],"result":"flag","lifetimes":[],"outlives":[],"modifiers":[]},
        "root":"root","nodes":nodes(seed),"refs":refs,"values":[],
        "symbols":[
            {"id":"guard","name":"p","scope":"body","kind":"parameter","type":"flag","mutable":false},
            {"id":"local","name":"v","scope":"body","kind":"local","type":"flag","mutable":true,"node":"bind"}
        ],
        "accesses":[
            {"node":"bind","symbol":"local","mode":"write"},
            {"node":"test","symbol":"guard","mode":"read"},
            {"node":"target","symbol":"local","mode":"write"},
            {"node":"read","symbol":"local","mode":"read"}
        ],
        "places":[{"id":"place","node":"target","access":"write","mode":"value","type":"flag",
            "root":{"symbol":"local"},"path":[],"escapes":false}],
        "cfg":{"entry":"entry","exits":[{"id":"exit","kind":"normal"}],"edges":edges(seed)}
    })
}

fn coverage() -> Coverage {
    let yes = json!({"status":"supported","description":"example"});
    serde_json::from_value(json!({
        "capabilities":{"aliasing":yes,"types":yes,"evaluation-order":yes,"resolution":yes,"mutability":yes},
        "layers":{"ast":yes,"cfg":yes,"place":yes,"ref":yes,"symbol":yes,"type":yes}
    })).unwrap()
}

pub(super) fn observe(sample: Value, policy: &str) -> Derived {
    observe_with(sample, policy, |_| {})
}

pub(super) fn observe_with(sample: Value, policy: &str, edit: impl FnOnce(&mut Value)) -> Derived {
    let f: Function = serde_json::from_value(sample).unwrap();
    let mut unit = json!({
        "id":"unit","language":{"name":"example","version":"1"},
        "toolchain":{"name":"frontend","version":"1"},"configuration":[],
        "target":{"triple":"example","pointer_width":64},
        "semantics":{"integer_overflow":"wrapping","exceptions":"none"},
        "files":[],"namespaces":[],"imports":[],"values":[],"instances":[],
        "definitions":[{"id":"definition","name":"function","kind":"function","scope":"unit",
            "stable_identity":"function","callable":{"parameters":["flag"],"result":"flag","generics":0}}],
        "types":[
            {"id":"flag","spelling":"flag","key":"example:flag","kind":"bool"},
            {"id":"unit","spelling":"unit","kind":"unit"},
            {"id":"never","spelling":"never","kind":"bottom"}
        ]
    });
    edit(&mut unit);
    let unit: Unit = serde_json::from_value(unit).unwrap();
    let contracts = Contracts::parse_all(&[policy]).unwrap();
    let tables = Tables::with_contracts(&unit, &contracts).unwrap();
    derive(&coverage(), &f, &tables)
}

pub(super) fn returning() -> Value {
    let mut f = example(true);
    let mut arg = node("result", "literal", &[], "flag");
    arg["value"] = json!({"kind":"bool","value":"false"});
    let ret = node("leave", "return", &["result"], "never");
    let stmt = node("unreached", "expression_statement", &["leave"], "unit");
    let mut block = node("other", "block", &["unreached"], "never");
    block["adjustments"] = json!([{"kind":"example:never","target":"unit"}]);
    f["nodes"][8]["children"] = json!(["test", "then", "other"]);
    f["nodes"]
        .as_array_mut()
        .unwrap()
        .extend([arg, ret, stmt, block]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[4]["target"] = json!("result");
    edges.push(json!({"id":"a","source":"result","kind":"normal","target":"leave"}));
    edges.push(json!({"id":"b","source":"leave","kind":"return","target":"exit"}));
    f
}

pub(super) fn nested() -> Value {
    let mut f = returning();
    f["signature"]["parameters"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "position":1,"symbol":"choice","type":"flag","bindings":["choice"]
        }));
    f["symbols"].as_array_mut().unwrap().push(json!({
        "id":"choice","kind":"parameter","scope":"body","mutable":false,"name":"q","type":"flag"
    }));
    f["refs"].as_array_mut().unwrap().push(json!({
        "node":"outer","status":"resolved","target":{"kind":"symbol","id":"choice"}
    }));
    f["accesses"].as_array_mut().unwrap().push(json!({
        "node":"outer","symbol":"choice","mode":"read"
    }));
    f["nodes"][11]["children"][1] = json!("outer_stmt");
    f["nodes"].as_array_mut().unwrap().extend([
        node("outer", "identifier", &[], "flag"),
        node("outer_arm", "block", &["join"], "unit"),
        node("outside", "if", &["outer", "outer_arm"], "unit"),
        node("outer_stmt", "expression_statement", &["outside"], "unit"),
    ]);
    let edges = f["cfg"]["edges"].as_array_mut().unwrap();
    edges[2]["target"] = json!("outer");
    edges[11]["target"] = json!("outer_arm");
    for (source, kind, target) in [
        ("outer", "true", "test"),
        ("outer", "false", "outside"),
        ("outer_arm", "normal", "outside"),
        ("outside", "normal", "outer_stmt"),
        ("outer_stmt", "normal", "read"),
    ] {
        edges.push(
            json!({"id":format!("n{target}_{kind}"),"source":source,"kind":kind,"target":target}),
        );
    }
    f
}

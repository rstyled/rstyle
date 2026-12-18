//! Observe ordered field metadata from a concrete type descriptor.
//! Unknown tag syntax, missing metadata and a nonstandard receiver stay unknown.
use super::{DefinitionKind, Node, NodeKind, Scalar, TypeKind, Walk};
use crate::cpg::model::{Definition, Dispatch, Type};
use crate::runtime_bounds::contracts::QuotedAttributes;

impl<'a> Walk<'_, '_, 'a> {
    pub(super) fn standard_type(&self, ty: &Type, operation: &str) -> bool {
        ty.definition
            .as_deref()
            .and_then(|id| self.facts.tables.definition(id).ok())
            .is_some_and(|d| d.standard && d.operation.as_deref() == Some(operation))
    }

    pub(super) fn same_reflected_type(&self, a: &str, b: &str) -> Option<bool> {
        if a == b {
            return Some(true);
        }
        let at = self.facts.type_of(a)?;
        let bt = self.facts.type_of(b)?;
        if at.definition != bt.definition {
            return Some(false);
        }
        self.profile
            .require(super::ScalarRule::FieldTagsAffectIdentity)?;
        let tags = self.facts.tables.extension(&self.profile.reflect.tags)?;
        (tags.get(a)? != tags.get(b)?).then_some(false)
    }

    pub(super) fn reflection_operation(&self, key: &str) -> bool {
        let p = &self.profile.reflect;
        key == p.type_for || key == p.type_field || key == p.tag_get
    }

    pub(super) fn reflection_call(
        &mut self,
        node: &'a Node,
        def: &Definition,
        depth: usize,
    ) -> Option<Scalar> {
        let p = &self.profile.reflect;
        let op = def.operation.as_deref()?;
        let receiver = self.child(node, 0)?;
        let r = self.facts.reference(node)?;
        if op == p.type_for {
            let [instance] = r.instance_arguments.as_deref()? else {
                return None;
            };
            if def.kind != DefinitionKind::Function
                || r.dispatch != Some(Dispatch::Static)
                || node.children.len() != 1
                || receiver.kind != NodeKind::Identifier
                || !receiver.children.is_empty()
                || self.facts.resolved(receiver)?.1.id != def.id
                || !self.standard_type(self.facts.ty(node)?, &p.type_object)
                || self.facts.type_of(instance)?.kind != TypeKind::Record
            {
                return None;
            }
            return Some(Scalar::ReflectedType(instance.to_owned()));
        }
        self.reflect_method(node, def, depth)
    }

    fn reflect_method(&mut self, node: &'a Node, def: &Definition, depth: usize) -> Option<Scalar> {
        let p = &self.profile.reflect;
        let op = def.operation.as_deref()?;
        let receiver = self.child(node, 0)?;
        let r = self.facts.reference(node)?;
        if def.kind != DefinitionKind::Method
            || node.children.len() != 2
            || def.callable.as_ref()?.receiver.as_ref() != receiver.ty.as_ref()
        {
            return None;
        }
        if op == p.type_field
            && r.dispatch == Some(Dispatch::Dynamic)
            && self.standard_type(self.facts.ty(node)?, &p.struct_field)
        {
            let Scalar::ReflectedType(id) = self.value(receiver, depth)? else {
                return None;
            };
            let index = self.index(self.child(node, 1)?, depth)?;
            return self.metadata_field(&id, index);
        }
        if op == p.tag_get
            && r.dispatch == Some(Dispatch::Method)
            && self.standard_type(self.facts.ty(receiver)?, &p.struct_tag)
            && self.facts.ty(node)?.kind == TypeKind::String
        {
            return self.tag_value(node, receiver, depth);
        }
        None
    }

    fn tag_value(&mut self, node: &'a Node, receiver: &'a Node, depth: usize) -> Option<Scalar> {
        let Scalar::Text(tag) = self.value(receiver, depth)? else {
            return None;
        };
        let Scalar::Text(key) = self.value(self.child(node, 1)?, depth)? else {
            return None;
        };
        let syntax = self.profile.reflect.lookup.as_ref()?;
        Some(Scalar::Text(tag_get(syntax, &tag, &key)?.to_vec()))
    }

    fn metadata_field(&self, id: &str, index: usize) -> Option<Scalar> {
        self.facts.type_of(id)?.fields.as_ref()?.get(index)?;
        let tags = self
            .facts
            .tables
            .extension(&self.profile.reflect.tags)?
            .get(id)?
            .as_object()?;
        let hex = match tags.get(&index.to_string()) {
            Some(value) => value.as_str()?,
            None => "",
        };
        if hex.len() > 8192 || !hex.len().is_multiple_of(2) || !hex.is_ascii() {
            return None;
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect::<Option<Vec<_>>>()?;
        // Keep only the field whose value is established. Other metadata members
        // of the returned struct cannot be fetched from this partial record.
        Some(Scalar::Record(std::sync::Arc::new(
            std::collections::BTreeMap::from([(
                self.profile.reflect.tag_member.clone(),
                Scalar::Text(bytes),
            )]),
        )))
    }
}

// The frontend supplies a single-byte grammar and the lookup policy. Escapes
// require producer-specific decoding, so an escaped or malformed field is unknown.
fn tag_get<'a>(syntax: &QuotedAttributes, mut bytes: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    std::str::from_utf8(bytes).ok()?;
    let delimiters = [
        syntax.separator,
        syntax.assignment,
        syntax.quote,
        syntax.escape,
    ];
    if !delimiters.iter().all(char::is_ascii) {
        return None;
    }
    let [separator, assignment, quote, escape] = delimiters.map(|c| c as u8);
    let mut found = None;
    loop {
        while bytes.first() == Some(&separator) {
            bytes = &bytes[1..]
        }
        if bytes.is_empty() {
            return Some(found.unwrap_or(&[]));
        }
        let n = bytes
            .iter()
            .position(|b| b.is_ascii_control() || [separator, assignment, quote].contains(b))?;
        let name = &bytes[..n];
        if name.is_empty() || !bytes[n..].starts_with(&[assignment, quote]) {
            return None;
        }
        let value = &bytes[n + 2..];
        let end = value
            .iter()
            .position(|b| *b < 0x20 || *b == quote || *b == escape)?;
        if value[end] != quote {
            return None;
        }
        if name == key && found.is_none() {
            found = Some(&value[..end]);
        }
        bytes = &value[end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{node, with_document, with_walk};
    use super::{Dispatch, NodeKind, Scalar, tag_get};
    use crate::cpg::model::{Document, Function};
    use serde_json::json;

    const METADATA: &[u8] = crate::cpg::test_captures::METADATA;

    fn metadata() -> Document {
        serde_json::from_slice(&zstd::decode_all(METADATA).unwrap()).unwrap()
    }

    fn field_name(doc: &mut Document) -> &mut Function {
        doc.unit
            .as_mut()
            .unwrap()
            .functions
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f.name == "fieldName")
            .unwrap()
    }

    #[test]
    fn only_known_well_formed_tags_yield_a_field_value() {
        let syntax = crate::cpg::test_captures::scalars()
            .reflect
            .lookup
            .as_ref()
            .unwrap();
        assert_eq!(tag_get(syntax, br#"k:"ab" k:"cd""#, b"k"), Some(&b"ab"[..]));
        assert_eq!(tag_get(syntax, br#"k:"ab""#, b"absent"), Some(&b""[..]));
        assert_eq!(tag_get(syntax, br#"k:"ab" bad:"#, b"k"), None);
        assert_eq!(tag_get(syntax, br#"k:"a\t""#, b"k"), None);
    }

    #[test]
    fn the_lookup_contract_supplies_the_grammar() {
        let mut syntax = super::QuotedAttributes {
            separator: ';',
            assignment: '=',
            quote: '\'',
            escape: '~',
        };
        let text = b"left='one';right='two'";
        assert_eq!(tag_get(&syntax, text, b"right"), Some(&b"two"[..]));
        assert_eq!(tag_get(&syntax, b"left='o~ne'", b"left"), None);
        assert_eq!(tag_get(&syntax, br#"left:"one""#, b"left"), None);
        syntax.separator = '↪';
        assert_eq!(tag_get(&syntax, text, b"left"), None);
    }

    #[test]
    fn type_for_requires_one_record_parameter_and_field_requires_dynamic_dispatch() {
        let mut doc = metadata();
        let string = field_name(&mut doc).signature.result.clone();
        for args in [vec![], vec![string]] {
            let mut changed = doc.clone();
            let reference = field_name(&mut changed)
                .refs
                .iter_mut()
                .find(|r| r.instance_arguments.is_some())
                .unwrap();
            reference.instance_arguments = Some(args);
            with_document(&changed, "fieldName", |walk| {
                assert_eq!(walk.call(node(walk, NodeKind::Call, 0), 0), None);
            });
        }
        let field = field_name(&mut doc)
            .refs
            .iter_mut()
            .find(|r| r.dispatch == Some(Dispatch::Dynamic))
            .unwrap();
        field.dispatch = Some(Dispatch::Method);
        with_document(&doc, "fieldName", |walk| {
            assert_eq!(walk.call(node(walk, NodeKind::Call, 1), 0), None);
        });
    }

    #[test]
    fn field_access_needs_a_concrete_reflected_type_and_get_needs_two_strings() {
        with_document(&metadata(), "fieldName", |walk| {
            let field = node(walk, NodeKind::Call, 1);
            let get = node(walk, NodeKind::Call, 2);
            let (_, get_def) = walk.facts.resolved(get).unwrap();
            let tag = walk.child(get, 0).unwrap();
            let index = walk.child(field, 1).unwrap();
            assert_eq!(walk.call(get, 0), Some(Scalar::Text(b"x".to_vec())));
            assert_eq!(walk.reflect_method(field, get_def, 0), None);
            assert_eq!(walk.tag_value(get, index, 0), None);
            assert_eq!(walk.tag_value(field, tag, 0), None);
        });
        with_walk(crate::cpg::test_captures::NUMERIC_RECORDS, "tags", |walk| {
            let field = node(walk, NodeKind::Call, 1);
            let receiver = walk.child(field, 0).unwrap();
            let symbol = walk.facts.local(receiver).unwrap();
            walk.store(symbol, Scalar::Interface(None)).unwrap();
            assert_eq!(walk.call(field, 0), None);
            walk.statement(node(walk, NodeKind::LocalDeclaration, 0), 0)
                .unwrap();
            assert!(matches!(walk.call(field, 0), Some(Scalar::Record(_))));
        });
    }

    #[test]
    fn field_metadata_requires_a_bounded_even_length_hex_string() {
        let mut doc = metadata();
        let id = field_name(&mut doc)
            .refs
            .iter()
            .find_map(|r| r.instance_arguments.as_ref())
            .unwrap()[0]
            .clone();
        for invalid in [
            json!([]),
            json!({"0":"f"}),
            json!({"0":"α"}),
            json!({"0":"zz"}),
            json!({"0":"00".repeat(4097)}),
        ] {
            doc.unit.as_mut().unwrap().extensions.as_mut().unwrap()
                [&crate::cpg::test_captures::scalars().reflect.tags][&id] = invalid;
            with_document(&doc, "fieldName", |walk| {
                assert_eq!(walk.metadata_field(&id, 0), None);
            });
        }
    }
}

//! Follows a value back to every expression that can have made it, through immutable locals,
//! the arguments of the calls on the way and what followed calls return.

use super::super::events::has_modifier;
use super::super::flow::syntax_gap;
use super::super::model::{
    self, Adjustment, Coverage, Definition, DefinitionKind, Dispatch, Function, Node, NodeKind,
    Ref, RefStatus, Symbol, TargetKind, Type, TypeKind,
};
use super::super::tree::{Body, Tables, parents};
use super::{Profile, Query, Reason};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Calls followed on the way to one origin.
const CALLS: usize = 4;
/// Expressions read inside one another.
const NESTED: usize = 256;
/// Expressions read for one function's answers.
const STEPS: usize = 4_096;

type Found<T> = Result<Vec<T>, Reason>;

/// A body, with what the trace asks of its tree.
struct Scope<'a> {
    body: Body<'a>,
    parents: HashMap<&'a str, &'a Node>,
}

impl<'a> Scope<'a> {
    fn of(function: &'a Function) -> Option<Rc<Self>> {
        let body = Body::new(function).ok()?;
        let parents = parents(function);
        Some(Rc::new(Self { body, parents }))
    }

    /// Whether a closure written in this body runs the node, not the body itself.
    fn in_closure(&self, node: &'a Node) -> bool {
        let mut inner = Some(node);
        std::iter::from_fn(|| {
            inner = self.parents.get(inner?.id.as_str()).copied();
            inner
        })
        .any(|outer| outer.kind == NodeKind::Closure)
    }

    /// Whether the body itself has a node of such a kind, not only a closure in it.
    fn runs(&self, such: impl Fn(NodeKind) -> bool) -> bool {
        let mut nodes = self.body.function.nodes.iter();
        nodes.any(|node| such(node.kind) && !self.in_closure(node))
    }

    /// Whether the body can return anything but the value of its last expression.
    fn leaves(&self) -> bool {
        self.runs(|kind| matches!(kind, NodeKind::Return | NodeKind::Propagate))
    }
}

/// Why a call of a function may not run its body, when that isn't certain. Some calls only make
/// a value that runs the body later, if at all: whether the first `yield` or the call itself
/// stops such a body is up to the language. And a modifier that the profile doesn't list may let
/// another body run in its place.
pub(super) fn later(
    (coverage, profile): (&Coverage, &Profile),
    function: &Function,
) -> Option<Reason> {
    let Some(scope) = Scope::of(function) else {
        return Some(Reason::Incomplete);
    };
    let modifiers = &function.signature.modifiers;
    let deferred = modifiers.iter().any(|modifier| modifier == "async")
        || matches!(scope.body.root(), Ok(root) if root.kind == NodeKind::Closure)
        || scope.runs(|kind| kind == NodeKind::Yield);
    if deferred {
        return Some(Reason::Deferred);
    }
    let fixed = modifiers.iter().all(|it| profile.fixed_bodies.contains(it));
    match fixed {
        true => syntax_gap(coverage, function).map(|_| Reason::Incomplete),
        false => Some(Reason::Replaceable),
    }
}

/// One activation of a body: the call that started it, in the activation that made the call.
/// The inspected function's has none, so it stands for all of them.
struct Frame<'a> {
    scope: Rc<Scope<'a>>,
    caller: Option<(Rc<Frame<'a>>, &'a Node)>,
}

/// Activations are told apart by identity: two of one body hold different values.
impl PartialEq for Frame<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// Where the trace reads, and how far it has come.
#[derive(Clone)]
pub(super) struct At<'a> {
    frame: Rc<Frame<'a>>,
    calls: usize,
    nested: usize,
}

impl<'a> At<'a> {
    pub fn body(&self) -> &Body<'a> {
        &self.frame.scope.body
    }

    pub fn in_closure(&self, node: &'a Node) -> bool {
        self.frame.scope.in_closure(node)
    }

    fn within(&self, frame: &Rc<Frame<'a>>) -> Self {
        Self {
            frame: Rc::clone(frame),
            ..self.clone()
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Root<'a> {
    Symbol(&'a str),
    Node(&'a str),
}

#[derive(Clone, PartialEq)]
pub(super) struct Place<'a> {
    frame: Rc<Frame<'a>>,
    pub root: Root<'a>,
    pub path: Vec<&'a str>,
    /// The type of what is there, once only its interface shows.
    object: Option<&'a str>,
}

impl<'a> Place<'a> {
    fn new(at: &At<'a>, root: Root<'a>) -> Self {
        Self {
            frame: Rc::clone(&at.frame),
            root,
            path: Vec::new(),
            object: None,
        }
    }

    pub fn at(&self, at: &At<'a>) -> bool {
        self.frame == at.frame
    }
}

#[derive(Clone, PartialEq)]
enum Value<'a> {
    /// The function with this definition.
    Function(&'a str),
    Address(Place<'a>),
}

/// An expression partly read: what it is depends on whether it is borrowed or used.
enum State<'a> {
    Unread(&'a Node),
    Places(Vec<Place<'a>>),
    Values(Vec<Value<'a>>),
}

/// What one call enters, and the objects whose types chose it.
#[derive(Default)]
pub(super) struct Called<'a> {
    pub bodies: Vec<&'a Function>,
    pub objects: Vec<(&'a str, Place<'a>)>,
}

pub(super) struct Trace<'q, 'a> {
    query: &'q Query<'q, 'a>,
    scopes: RefCell<HashMap<&'a str, Option<Rc<Scope<'a>>>>>,
    steps: Cell<usize>,
}

impl<'q, 'a> Trace<'q, 'a> {
    pub fn new(query: &'q Query<'q, 'a>) -> Self {
        Self {
            query,
            scopes: RefCell::default(),
            steps: Cell::new(0),
        }
    }

    fn scope(&self, function: &'a Function) -> Option<Rc<Scope<'a>>> {
        let mut scopes = self.scopes.borrow_mut();
        let known = scopes.entry(function.id.as_str());
        known.or_insert_with(|| Scope::of(function)).clone()
    }

    /// Any activation of a function.
    pub fn start(&self, function: &'a Function) -> Option<At<'a>> {
        let scope = self.scope(function)?;
        Some(At {
            frame: Rc::new(Frame {
                scope,
                caller: None,
            }),
            calls: 0,
            nested: 0,
        })
    }

    /// The activation of `body` that a call starts.
    pub fn enter(
        &self,
        (at, call): (&At<'a>, &'a Node),
        body: &'a Function,
    ) -> Result<At<'a>, Reason> {
        if at.calls >= CALLS {
            return Err(Reason::Depth);
        }
        if let Some(gap) = self.query.gap(body) {
            return Err(gap);
        }
        let scope = self.scope(body).ok_or(Reason::Incomplete)?;
        Ok(At {
            frame: Rc::new(Frame {
                scope,
                caller: Some((Rc::clone(&at.frame), call)),
            }),
            calls: at.calls + 1,
            nested: at.nested,
        })
    }

    fn deeper(&self, at: &At<'a>) -> Result<At<'a>, Reason> {
        self.steps.set(self.steps.get() + 1);
        if self.steps.get() > STEPS || at.nested >= NESTED {
            return Err(Reason::Depth);
        }
        Ok(At {
            nested: at.nested + 1,
            ..at.clone()
        })
    }

    /// What a call can enter, if every body it can choose starts at the call.
    pub fn called(&self, at: &At<'a>, call: &'a Node) -> Result<Called<'a>, Reason> {
        let called = self.chosen(at, call)?;
        let mut bodies = called.bodies.iter();
        match bodies.find_map(|body| self.query.later.get(body.id.as_str())) {
            Some(&reason) => Err(reason),
            None => Ok(called),
        }
    }

    fn chosen(&self, at: &At<'a>, call: &'a Node) -> Result<Called<'a>, Reason> {
        let reference = at.body().reference(&call.id).ok_or(Reason::Incomplete)?;
        let traced = match reference.dispatch {
            Some(Dispatch::FunctionValue) => true,
            Some(Dispatch::Dynamic) => self.by_object(reference),
            _ => false,
        };
        if !traced {
            let bodies = vec![self.named(reference)?];
            return Ok(Called {
                bodies,
                ..Called::default()
            });
        }
        if at.in_closure(call) || reference.closure.is_some() {
            return Err(Reason::Closure);
        }
        let callee = at.body().child(call, 0).map_err(|_| Reason::Incomplete)?;
        match reference.dispatch {
            Some(Dispatch::Dynamic) => self.dynamic(at, reference, callee),
            _ => self.pointed(at, callee),
        }
    }

    /// Whether the receiver's own type decides, not the reference.
    fn by_object(&self, reference: &Ref) -> bool {
        let target = reference.target.as_ref().and_then(|it| it.id.as_deref());
        let member = self.query.tables.named_definition(target);
        reference.selected.is_none()
            && member.is_some_and(|member| self.query.tables.interface_member(member))
    }

    /// The function a reference itself names.
    fn named(&self, reference: &Ref) -> Result<&'a Function, Reason> {
        if reference.status == RefStatus::Unresolved {
            return Err(Reason::Incomplete);
        }
        let named = reference.selected.as_ref().or(reference.target.as_ref());
        let target = named.ok_or(Reason::Generic)?;
        let definition = self.query.tables.named_definition(target.id.as_deref());
        let definition = definition.ok_or(Reason::NoBody)?;
        if matches!(
            definition.kind,
            DefinitionKind::Constant | DefinitionKind::Static
        ) {
            return Err(Reason::Global);
        }
        if reference.selected.is_none() && self.query.tables.interface_member(definition) {
            return Err(Reason::Implementation);
        }
        let function = self.body(definition)?;
        let called = reference.target.as_ref().and_then(|it| it.id.as_deref());
        let of_called = |id: Option<&str>| id.is_some() && id == called;
        let chosen = of_called(Some(&definition.id)) || of_called(definition.implements.as_deref());
        // A selected definition that isn't the called member's is what the call runs on the way.
        match reference.selected.is_none() || chosen {
            true => Ok(function),
            false => Err(Reason::Implicit),
        }
    }

    fn body(&self, definition: &'a Definition) -> Result<&'a Function, Reason> {
        let function = self.query.tables.function(&definition.id);
        function.ok_or(Reason::NoBody)
    }

    fn pointed(&self, at: &At<'a>, callee: &'a Node) -> Result<Called<'a>, Reason> {
        let mut called = Called::default();
        for value in self.values(at, callee)? {
            let Value::Function(id) = value else {
                return Err(Reason::Converted);
            };
            let body = self.query.tables.function(id).ok_or(Reason::NoBody)?;
            called.bodies.push(body);
        }
        Ok(called)
    }

    fn dynamic(
        &self,
        at: &At<'a>,
        reference: &'a Ref,
        receiver: &'a Node,
    ) -> Result<Called<'a>, Reason> {
        let member = reference.target.as_ref().and_then(|it| it.id.as_deref());
        let member = self.query.tables.named_definition(member);
        let member = member.ok_or(Reason::Incomplete)?;
        // An interface with arguments of its own can be implemented twice for one type.
        let interface = match reference.instance_arguments.as_deref() {
            Some([own]) => self.ty(own)?,
            _ => return Err(Reason::Generic),
        };
        if interface.kind != TypeKind::Interface {
            return Err(Reason::Generic);
        }
        // An implementation that leaves a member to its default body, or that another unit has,
        // is no definition here that implements the member.
        if !has_modifier(member, "abstract") || member.scope != model::Scope::Unit {
            return Err(Reason::Implementation);
        }
        let mut called = Called::default();
        for value in self.values(at, receiver)? {
            let Value::Address(place) = value else {
                return Err(Reason::Converted);
            };
            let ty = place.object.ok_or(Reason::Converted)?;
            let body = self.implementation(member, ty)?;
            if !called.bodies.iter().any(|known| known.id == body.id) {
                called.bodies.push(body);
            }
            called.objects.push((ty, place));
        }
        Ok(called)
    }

    fn ty(&self, id: &str) -> Result<&'a Type, Reason> {
        self.query.tables.ty(id).map_err(|_| Reason::Incomplete)
    }

    /// The one definition that implements a member for a type, if every implementation has to
    /// define the member and is among those of this unit. The ID of a type doesn't show all of
    /// its arguments, and two types of other units can share one. So the object's type and every
    /// other that could be the same have to be exact.
    fn implementation(&self, member: &'a Definition, id: &str) -> Result<&'a Function, Reason> {
        let object = self.ty(id)?;
        if object.kind == TypeKind::Parameter {
            return Err(Reason::Generic);
        }
        if !self.exact(object) {
            return Err(Reason::Implementation);
        }
        let mut chosen = None;
        let implementations = self.query.implementations.get(member.id.as_str());
        for &definition in implementations.into_iter().flatten() {
            let owner = definition.callable.as_ref();
            let owner = owner.and_then(|callable| callable.owner_type.as_deref());
            let owner = self.ty(owner.ok_or(Reason::Implementation)?)?;
            let another = !matches!(
                owner.kind,
                TypeKind::Record
                    | TypeKind::Sum
                    | TypeKind::Parameter
                    | TypeKind::Closure
                    | TypeKind::Opaque
            );
            let second = owner.id == object.id && chosen.replace(definition).is_some();
            if second || !(another || self.exact(owner)) {
                return Err(Reason::Implementation);
            }
        }
        self.body(chosen.ok_or(Reason::Implementation)?)
    }

    /// Whether a type is a record or a sum that this unit declares, without any parameter.
    fn exact(&self, ty: &Type) -> bool {
        let words = &self.query.profile.parameters;
        let declared = self
            .query
            .tables
            .named_definition(ty.definition.as_deref())
            .filter(|definition| definition.scope == model::Scope::Unit);
        let taken = declared
            .and_then(|definition| definition.extensions.get(&words.extension))
            .and_then(|extension| extension.pointer(&words.kinds)?.as_array());
        matches!(ty.kind, TypeKind::Record | TypeKind::Sum) && taken.is_some_and(Vec::is_empty)
    }

    /// What an expression's value can be, after its adjustments.
    fn values(&self, at: &At<'a>, node: &'a Node) -> Found<Value<'a>> {
        let at = &self.deeper(at)?;
        let state = self.adjusted(at, node)?;
        self.read(at, state)
    }

    fn read(&self, at: &At<'a>, state: State<'a>) -> Found<Value<'a>> {
        match state {
            State::Unread(node) => self.computed(at, node),
            State::Places(places) => joined(places, |place| self.load(at, &place)),
            State::Values(values) => Ok(values),
        }
    }

    fn adjusted(&self, at: &At<'a>, node: &'a Node) -> Result<State<'a>, Reason> {
        let mut state = match self.places(at, node) {
            Some(places) => State::Places(places?),
            None => State::Unread(node),
        };
        let mut ty = node.ty.as_deref();
        for adjustment in node.adjustments.iter().flatten() {
            state = self.adjust(at, (state, ty), adjustment)?;
            ty = adjustment.target.as_deref();
        }
        Ok(state)
    }

    fn adjust(
        &self,
        at: &At<'a>,
        (state, ty): (State<'a>, Option<&'a str>),
        adjustment: &'a Adjustment,
    ) -> Result<State<'a>, Reason> {
        match (adjustment.kind.as_str(), adjustment.mode.as_deref()) {
            ("auto_deref", _) => {
                self.pointee(ty)?;
                pointees(self.read(at, state)?).map(State::Places)
            }
            ("auto_ref", Some("shared" | "exclusive")) => {
                self.borrowed(at, state).map(State::Values)
            }
            ("overloaded_deref", _) => Err(Reason::Implicit),
            ("unsize", _) => {
                let values = self.read(at, state)?;
                self.hidden(values, (ty, adjustment.target.as_deref()))
            }
            (kind, _) => {
                let values = self.read(at, state)?;
                let functions = values
                    .iter()
                    .all(|value| matches!(value, Value::Function(_)));
                (functions && kind == self.query.profile.function_pointer)
                    .then_some(State::Values(values))
                    .ok_or(Reason::Converted)
            }
        }
    }

    /// What a reference refers to. No other type's dereference is known to follow it.
    fn pointee(&self, ty: Option<&str>) -> Result<&'a Type, Reason> {
        let ty = self.ty(ty.ok_or(Reason::Converted)?)?;
        let target = ty.target.as_deref();
        let target = target.filter(|_| ty.kind == TypeKind::Reference);
        self.ty(target.ok_or(Reason::Converted)?)
    }

    /// References whose new type shows only an interface of what they refer to.
    fn hidden(
        &self,
        values: Vec<Value<'a>>,
        (from, to): (Option<&str>, Option<&str>),
    ) -> Result<State<'a>, Reason> {
        let (from, to) = (self.pointee(from)?, self.pointee(to)?);
        if to.kind != TypeKind::Interface {
            return Err(Reason::Converted);
        }
        let mut places = pointees(values)?;
        if from.kind != TypeKind::Interface {
            for place in &mut places {
                place.object = Some(&from.id);
            }
        }
        Ok(State::Values(addresses(places)))
    }

    /// The addresses of the places an expression names, or of the temporary it makes.
    fn borrowed(&self, at: &At<'a>, state: State<'a>) -> Found<Value<'a>> {
        let node = match state {
            State::Places(places) => return Ok(addresses(places)),
            State::Values(_) => return Err(Reason::Converted),
            State::Unread(node) => node,
        };
        match node.kind {
            NodeKind::Call
            | NodeKind::RecordConstruction
            | NodeKind::Literal
            | NodeKind::Tuple
            | NodeKind::Array => {
                let place = Place::new(at, Root::Node(&node.id));
                Ok(vec![Value::Address(place)])
            }
            NodeKind::Identifier => self.identified(at, node).and(Err(Reason::Expression)),
            NodeKind::Closure => Err(Reason::Closure),
            _ => Err(Reason::Expression),
        }
    }

    /// The places an expression names, if it is one that names any.
    fn places(&self, at: &At<'a>, node: &'a Node) -> Option<Found<Place<'a>>> {
        match node.kind {
            NodeKind::Identifier => {
                let target = at.body().reference(&node.id)?.target.as_ref()?;
                let symbol = target.id.as_deref();
                let symbol = symbol.filter(|_| target.kind == TargetKind::Symbol)?;
                Some(Ok(vec![Place::new(at, Root::Symbol(symbol))]))
            }
            NodeKind::FieldAccess => Some(self.member(at, node)),
            NodeKind::IndexAccess => Some(Err(Reason::Stored)),
            _ if dereference(node) => Some(self.dereferenced(at, node)),
            _ => None,
        }
    }

    fn member(&self, at: &At<'a>, node: &'a Node) -> Found<Place<'a>> {
        let at = &self.deeper(at)?;
        let base = at.body().child(node, 0).map_err(|_| Reason::Incomplete)?;
        let member = node.member.as_deref().ok_or(Reason::Incomplete)?;
        let mut places = match self.adjusted(at, base)? {
            State::Places(places) => places,
            state => pointees(self.borrowed(at, state)?)?,
        };
        for place in &mut places {
            place.path.push(member);
            place.object = None;
        }
        Ok(places)
    }

    fn dereferenced(&self, at: &At<'a>, node: &'a Node) -> Found<Place<'a>> {
        let overloaded = at.body().reference(&node.id);
        if overloaded.is_some_and(|it| it.dispatch != Some(Dispatch::Builtin)) {
            return self.reached(at, node);
        }
        let operand = at.body().child(node, 0).map_err(|_| Reason::Incomplete)?;
        self.pointee(adjusted_type(operand))?;
        pointees(self.values(at, operand)?)
    }

    /// The places an overloaded operator's result refers to.
    pub fn reached(&self, at: &At<'a>, node: &'a Node) -> Found<Place<'a>> {
        if at.in_closure(node) {
            return Err(Reason::Closure);
        }
        pointees(self.returned(at, node)?)
    }

    /// The value an expression computes, before its adjustments.
    fn computed(&self, at: &At<'a>, node: &'a Node) -> Found<Value<'a>> {
        match node.kind {
            NodeKind::Identifier => self.identified(at, node),
            NodeKind::Reference => {
                // Only a reference is known to keep to its place, however it was borrowed.
                self.pointee(node.ty.as_deref())?;
                let operand = at.body().child(node, 0).map_err(|_| Reason::Incomplete)?;
                let at = &self.deeper(at)?;
                self.borrowed(at, self.adjusted(at, operand)?)
            }
            NodeKind::Cast => {
                let operand = at.body().child(node, 0).map_err(|_| Reason::Incomplete)?;
                let values = self.values(at, operand)?;
                let same = node.ty.is_some() && node.ty.as_deref() == adjusted_type(operand);
                same.then_some(values).ok_or(Reason::Converted)
            }
            NodeKind::Block => self.last(at, node),
            NodeKind::If => match node.children[..] {
                [_, ref then, ref other] => joined([then, other], |arm| {
                    let arm = at.body().node(arm).map_err(|_| Reason::Incomplete)?;
                    self.values(at, arm)
                }),
                _ => Err(Reason::Expression),
            },
            NodeKind::Call => self.returned(at, node),
            NodeKind::Closure => Err(Reason::Closure),
            _ => Err(Reason::Expression),
        }
    }

    /// The function an identifier names.
    fn identified(&self, at: &At<'a>, node: &'a Node) -> Found<Value<'a>> {
        let reference = at.body().reference(&node.id).ok_or(Reason::Expression)?;
        let function = self.named(reference)?;
        Ok(vec![Value::Function(&function.definition)])
    }

    fn last(&self, at: &At<'a>, block: &'a Node) -> Found<Value<'a>> {
        if block.label.is_some() {
            return Err(Reason::Leaves);
        }
        let transparent = &self.query.profile.transparent_blocks;
        let plain = block.modifiers.iter().all(|it| transparent.contains(it));
        let last = block.children.last().filter(|_| plain);
        let last = last.ok_or(Reason::Expression)?;
        let last = at.body().node(last).map_err(|_| Reason::Incomplete)?;
        self.values(at, last)
    }

    /// What the one function a call enters returns.
    fn returned(&self, at: &At<'a>, call: &'a Node) -> Found<Value<'a>> {
        let called = self.called(at, call).map_err(|reason| match reason {
            Reason::NoBody | Reason::Deferred | Reason::Replaceable => Reason::Result,
            reason => reason,
        })?;
        let [body] = called.bodies[..] else {
            return Err(Reason::Result);
        };
        let within = self.enter((at, call), body)?;
        if within.frame.scope.leaves() {
            return Err(Reason::Leaves);
        }
        let root = within.body().root().map_err(|_| Reason::Incomplete)?;
        let values = self.values(&within, root)?;
        // Its own locals are gone.
        let gone = |value: &Value<'a>| matches!(value, Value::Address(at) if at.at(&within));
        match values.iter().any(gone) {
            true => Err(Reason::Result),
            false => Ok(values),
        }
    }

    /// What a place holds: only a whole local or parameter that keeps its first value.
    fn load(&self, at: &At<'a>, place: &Place<'a>) -> Found<Value<'a>> {
        let at = &at.within(&place.frame);
        let symbol = match place.root {
            Root::Symbol(id) if place.path.is_empty() => at.body().symbol(id),
            _ => return Err(Reason::Stored),
        };
        let symbol = symbol.map_err(|_| Reason::Incomplete)?;
        if place.object.is_some() {
            return Err(Reason::Converted);
        }
        if symbol.mutable {
            return Err(Reason::Mutable);
        }
        match symbol.kind.as_str() {
            "local" => self.initial(at, symbol),
            "parameter" | "receiver" => self.argument(at, symbol),
            _ => Err(Reason::Expression),
        }
    }

    fn initial(&self, at: &At<'a>, symbol: &'a Symbol) -> Found<Value<'a>> {
        let binding = symbol.node.as_deref();
        let binding = binding.and_then(|id| at.body().node(id).ok());
        let binding = binding.filter(|node| {
            node.kind == NodeKind::PatternBinding
                && node.binding_mode.as_deref() == Some("value")
                && node.adjustments.is_none()
        });
        let binding = binding.ok_or(Reason::Pattern)?;
        let declaration = at.frame.scope.parents.get(binding.id.as_str());
        let declaration = declaration.filter(|node| node.kind == NodeKind::LocalDeclaration);
        let declaration = declaration.ok_or(Reason::Pattern)?;
        let parts = at.body().children(declaration);
        let parts = parts.map_err(|_| Reason::Incomplete)?;
        let written = parts
            .into_iter()
            .filter(|part| part.kind != NodeKind::TypeAnnotation && !std::ptr::eq(*part, binding));
        match written.collect::<Vec<_>>()[..] {
            [] => Err(Reason::Uninitialized),
            [initializer] => self.values(at, initializer),
            _ => Err(Reason::Pattern),
        }
    }

    /// The argument the activation's own call binds to a parameter.
    fn argument(&self, at: &At<'a>, symbol: &'a Symbol) -> Found<Value<'a>> {
        let position = position(at.body().function, symbol)?;
        let (caller, call) = at.frame.caller.as_ref().ok_or(Reason::Parameter)?;
        let at = &at.within(caller);
        let dispatch = at.body().reference(&call.id).and_then(|it| it.dispatch);
        let operands = dispatch == Some(Dispatch::Overloaded);
        let argument = match operands {
            true => call.children.get(position).map(String::as_str),
            false => {
                let arguments = at.body().arguments(call);
                let arguments = arguments.map_err(|_| Reason::Incomplete)?;
                let mut bound = arguments
                    .iter()
                    .filter(|argument| argument.position == Some(position));
                let whole = bound.next().filter(|it| it.node.id == it.value.id);
                whole
                    .filter(|_| bound.next().is_none())
                    .map(|argument| argument.node.id.as_str())
            }
        };
        let argument = argument.and_then(|id| at.body().node(id).ok());
        self.values(at, argument.ok_or(Reason::Expression)?)
    }
}

/// The number of the argument a symbol is all of: a receiver's is 0. A pattern gives its parts
/// symbols of their own. A symbol of another type than its parameter's can refer to the argument,
/// or only spell the same type in another way.
fn position(function: &Function, symbol: &Symbol) -> Result<usize, Reason> {
    let signature = &function.signature;
    let receiver = signature.receiver.as_ref();
    if receiver.is_some_and(|receiver| receiver.symbol == symbol.id) {
        return Ok(0);
    }
    let mut parameters = signature.parameters.iter();
    let parameter = parameters.find(|it| it.symbol == symbol.id);
    let parameter = parameter.ok_or(Reason::Pattern)?;
    if symbol.ty.as_ref() != Some(&parameter.ty) {
        return Err(Reason::Converted);
    }
    Ok(parameter.position + usize::from(receiver.is_some()))
}

pub(super) fn dereference(node: &Node) -> bool {
    node.kind == NodeKind::Operator
        && node.operator.as_deref() == Some("deref")
        && node.children.len() == 1
}

/// An expression's type after its adjustments.
pub(super) fn adjusted_type(node: &Node) -> Option<&str> {
    match node.adjustments.as_deref() {
        Some([.., last]) => last.target.as_deref(),
        _ => node.ty.as_deref(),
    }
}

pub(super) fn reference_mode<'a>(tables: &Tables<'a>, ty: &str) -> Option<&'a str> {
    let ty = tables.ty(ty).ok()?;
    let mode = ty.mode.as_deref();
    mode.filter(|_| ty.kind == TypeKind::Reference)
}

fn addresses(places: Vec<Place<'_>>) -> Vec<Value<'_>> {
    places.into_iter().map(Value::Address).collect()
}

fn pointees(values: Vec<Value<'_>>) -> Found<Place<'_>> {
    values
        .into_iter()
        .map(|value| match value {
            Value::Address(place) => Ok(place),
            Value::Function(_) => Err(Reason::Converted),
        })
        .collect()
}

/// Everything `read` finds of each item, once each. One that isn't known leaves it all unknown.
fn joined<T, U: PartialEq>(
    items: impl IntoIterator<Item = T>,
    read: impl Fn(T) -> Found<U>,
) -> Found<U> {
    let mut found = Vec::new();
    for item in items {
        for value in read(item)? {
            if !found.contains(&value) {
                found.push(value);
            }
        }
    }
    Ok(found)
}

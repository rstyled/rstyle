//! Library operation contracts: per-invocation step bounds that each frontend supplies
//! as data, so the engine never encodes one language's standard library.
//!
//! A frontend keys a library call as `<namespace>:<operation>`; the engine looks the key
//! up and instantiates the contract's step expression with the call's argument sizes.
//! The same files declare each operation's iteration and extent roles, so a frontend
//! recognizes traversals by key instead of carrying its own method tables.
mod accesses;
mod addresses;
mod allocation;
mod argument_reads;
mod byte_states;
mod call_roles;
mod communication_roles;
mod extension;
pub(crate) mod intervals;
mod invocation;
mod iteration;
mod iteration_roles;
mod local_initialization;
mod loops;
mod outcomes;
mod ranges;
mod repeats;
mod representations;
mod scalar_rules;
mod state;

pub use accesses::{ElementAccesses, Lookup, Overflow, RequiredConstants};
pub use addresses::AddressTransfer;
pub use allocation::{Allocation, Storage};
pub use argument_reads::ArgumentReads;
pub(crate) use argument_reads::{ArgumentScalar, FunctionPointer, UnnamedType};
pub use byte_states::ByteStates;
pub use call_roles::{CallRoles, CallRule};
pub use communication_roles::{CommunicationRoles, CommunicationRule};
pub use intervals::IntervalMembership;
pub use invocation::{CallForm, CallbackFree, TypeGuard};
pub use iteration_roles::{IterationRoles, IterationRule, MemberRelation};
pub use local_initialization::LocalInitialization;
pub use scalar_rules::{QuotedAttributes, ScalarRule};
pub use state::{StateArgument, StateCallbackFree};

pub use extension::{Control, Extension, Implicit};
pub use iteration::{
    ConsumerEffect, Dispatch, Dispatched, Extent, ExtentRole, Handed, ItemAgnostic, Iteration,
    Runs, StageEffect,
};
pub use loops::{Guard, LoopForm, OperatorRole};
pub use outcomes::{Cause, IntegerOutcomes};
pub use ranges::{RangeForm, Traversal};
pub use repeats::RepeatDemand;
pub use representations::{BitDomain, Reinterpretation};

use super::Bound;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub const SCHEMA: &str = "rstyle.library-contracts/1";

/// Contract files compiled into the engine, one per frontend namespace.
const EMBEDDED: &[&str] = &[
    include_str!("contracts/rust.toml"),
    include_str!("contracts/cxx.toml"),
    include_str!("contracts/go.toml"),
    include_str!("contracts/py.toml"),
];

/// Per-invocation steps of one operation, over the sizes of its arguments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Steps {
    Const(u64),
    /// Size of argument `i` (the receiver is argument 0): a container's entry count,
    /// a string's length, or a scalar's value.
    Size(u32),
    Log(Box<Steps>),
    Add(Vec<Steps>),
    Mul(Vec<Steps>),
    Max(Vec<Steps>),
}

impl Steps {
    /// The steps as a bound, with each argument size supplied by `size`.
    pub fn instantiate<E>(
        &self,
        size: &mut dyn FnMut(u32) -> Result<Bound, E>,
    ) -> Result<Bound, E> {
        let mut all = |items: &[Self]| -> Result<Vec<Bound>, E> {
            items.iter().map(|item| item.instantiate(size)).collect()
        };
        Ok(match self {
            Self::Const(value) => Bound::Const(*value),
            Self::Size(index) => size(*index)?,
            Self::Log(value) => Bound::log(value.instantiate(size)?),
            Self::Add(items) => Bound::add(all(items)?),
            Self::Mul(items) => all(items)?.into_iter().fold(Bound::Const(1), Bound::mul),
            Self::Max(items) => Bound::Max(all(items)?),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    pub steps: Steps,
    /// Why the steps bound the operation.
    pub basis: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schema: String,
    namespace: String,
    scalar: Option<ScalarProfile>,
    pure_expressions: Option<PureExpressions>,
    flow: Option<FlowProfile>,
    resources: Option<ResourceProfile>,
    storage: Option<crate::cpg::storage::Profile>,
    targets: Option<crate::cpg::targets::Profile>,
    projected_flow: Option<crate::cpg::flow::ProjectionProfile>,
    #[serde(default)]
    contract: Vec<Entry>,
    #[serde(default)]
    stage: Vec<iteration::Entry<StageEffect>>,
    #[serde(default)]
    consumer: Vec<iteration::Entry<ConsumerEffect>>,
    #[serde(default)]
    extent: Vec<iteration::ExtentEntry>,
    #[serde(default)]
    callable: Vec<iteration::CallableEntry>,
    #[serde(default)]
    allocation: Vec<allocation::Entry>,
    #[serde(default)]
    callback_free: Vec<invocation::Entry>,
    #[serde(default)]
    state_callback_free: Vec<state::Entry>,
    #[serde(default)]
    extension: Vec<extension::ExtensionEntry>,
    #[serde(default, rename = "loop")]
    loops: Vec<loops::LoopEntry>,
    #[serde(default)]
    operator: Vec<loops::OperatorEntry>,
    #[serde(default)]
    range: Vec<ranges::RangeEntry>,
    #[serde(default)]
    traversal: Vec<ranges::TraversalEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    basis: String,
    steps: Steps,
    operations: Vec<String>,
}

/// A frontend opting into fixed-width, two's-complement scalar evaluation supplies
/// canonical operation keys. Division truncates toward zero, shifts do not mask their
/// count, and string indices and lengths count bytes. Arithmetic also requires a
/// unit that explicitly declares wrapping overflow.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarProfile {
    pub producer: ProducerContract,
    #[serde(default)]
    pub rules: std::collections::BTreeSet<ScalarRule>,
    pub true_constant: String,
    pub false_constant: String,
    pub unary_plus: String,
    pub byte_length: String,
    pub byte_constants: String,
    pub exact_integer_types: Vec<String>,
    pub slice_expression: String,
    pub slice_bounds: String,
    /// Lower, upper and capacity operands, in the order they may occur.
    pub slice_roles: [String; 3],
    pub ignored_field: String,
    pub channel_directions: Vec<String>,
    pub capacity: String,
    pub make: String,
    pub new_variable: String,
    pub unsafe_add: String,
    pub unsafe_slice: String,
    pub unsafe_slice_data: String,
    pub unsafe_string: String,
    pub unsafe_string_data: String,
    pub arbitrary_pointee: String,
    pub address_layouts: String,
    pub reflect: ReflectionProfile,
    pub constant_layout_queries: Vec<String>,
    pub uintptr: String,
    pub real_component: String,
    pub imaginary_component: String,
    pub complex_value: String,
    pub type_assertion: String,
    pub method_sets: String,
    pub method_targets: String,
    pub method_value: String,
    pub interface_sets: String,
    pub complex64: String,
    pub complex128: String,
    pub untyped_float: String,
    pub not_a_number: String,
    pub infinity: String,
    pub sign_bit: String,
    pub copy_sign: String,
    pub append: String,
    pub copy: String,
    pub clear: String,
    pub delete: String,
    pub close: String,
    pub send: String,
    pub receive: String,
    pub channel_types: String,
    pub spread_arguments: String,
    pub counted_loop_header: String,
    pub named_results: String,
    pub lexical_bindings: LexicalBindings,
    pub primitive_aliases: BTreeMap<String, String>,
    pub nil: String,
    pub minimum: String,
    pub maximum: String,
}

/// A declaration is keyed by its file ID, the separator, and the decimal
/// start offset. The kind distinguishes type parameters from other bindings.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LexicalBindings {
    pub extension: String,
    pub key_separator: String,
    pub kind_field: String,
    pub type_field: String,
    pub type_parameter: String,
}

/// Standard reflection definitions and the frontend's raw per-field tag table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReflectionProfile {
    pub lookup: Option<QuotedAttributes>,
    pub type_for: String,
    pub type_field: String,
    pub tag_get: String,
    pub type_object: String,
    pub struct_field: String,
    pub struct_tag: String,
    pub tags: String,
    pub tag_member: String,
}

/// A typed block yields its tail expression. The producer distinguishes overloaded
/// operators from built-in ones and emits decoded primitive literals. Only the
/// listed primitive type keys, operators and conversions can be interpreted.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PureExpressions {
    pub producer: ProducerContract,
    pub types: std::collections::BTreeSet<String>,
    pub operators: std::collections::BTreeSet<String>,
    pub casts: std::collections::BTreeSet<String>,
    /// Evaluate unguarded scalar patterns in order, with explicit endpoint roles.
    #[serde(default)]
    pub ordered_patterns: bool,
    /// Tuple patterns and their alternatives follow child order and share binding identities.
    #[serde(default)]
    pub tuple_patterns: bool,
    /// Immutable bindings preserve their tuple components for typed reads.
    #[serde(default)]
    pub tuple_locals: bool,
    /// A childless tuple construction with unit type is the empty product.
    #[serde(default)]
    pub unit_tuple: bool,
    /// A non-synthetic block's children are its statements, then its tail expression if it
    /// has one. The transfers that reach a block's, loop's or pre-test loop's own vertex are
    /// its completions: a normal one from inside a block after its last child, a break from a
    /// non-synthetic break node to that target with its one operand, and a pre-test loop's
    /// false exit from its guard. A completion without an operand delivers the empty product.
    #[serde(default)]
    pub unit_completions: bool,
    pub constructors: Option<SumConstructors>,
    pub tuple_payloads: Option<TuplePayloads>,
    /// Exact declaration values have the type and identity of the referenced constant.
    #[serde(default)]
    pub named_constants: bool,
    /// Convert source integer magnitudes modulo the destination width.
    #[serde(default)]
    pub modular_literals: bool,
    /// Methods returning the bit representation of a binary float as an unsigned integer.
    #[serde(default)]
    pub float_bits: std::collections::BTreeSet<String>,
    /// Membership of a closed integer in a fresh, completely specified interval.
    pub interval_membership: Option<IntervalMembership>,
    /// How a built-in integer operation without an ordinary result ends.
    pub integer_outcomes: Option<IntegerOutcomes>,
    /// How an access to one element of a sequence ends.
    pub element_accesses: Option<ElementAccesses>,
    /// Blocks evaluated while compiling.
    pub required_constants: Option<RequiredConstants>,
    pub byte_reads: Option<ByteReads>,
    pub slice_metadata: Option<SliceMetadata>,
    pub layout: Option<LayoutQueries>,
    pub node_observations: Option<NodeObservations>,
    pub field_patterns: Option<FieldPatterns>,
    /// Resolved bit-preserving calls and their destination value domains.
    pub reinterpretation: Option<Reinterpretation>,
    pub tagged_payloads: Option<TaggedPayloads>,
    pub leaf_calls: Option<LeafCalls>,
    /// Closed control transfers have explicit labels, branch edges and loop roles.
    pub structured_control: Option<StructuredControl>,
    /// Block declarations bind evaluated values to lexical symbols in order.
    #[serde(default)]
    pub local_bindings: bool,
    /// Separately opt in to flow evidence for direct by-value locals.
    pub local_initialization: Option<LocalInitialization>,
    /// Optional conditional reads of a directly passed scalar argument tail.
    pub argument_reads: Option<ArgumentReads>,
    /// Immutable locals retain all primitive fields of a disjoint record.
    #[serde(default)]
    pub record_locals: bool,
    /// A record construction with one operand more than its member names ends
    /// with its base, read after the named operands, which supplies each unnamed field.
    #[serde(default)]
    pub record_update_base: bool,
    /// A record local also keeps a field of a disjoint product type without a destructor,
    /// initialized by a construction in place or bound by value from such a field.
    #[serde(default)]
    pub nested_records: bool,
    /// Direct local writes have nonescaping places, RHS-before-place evaluation
    /// and a linear runtime path that omits inert item declarations.
    #[serde(default)]
    pub mutable_locals: bool,
    /// A single flat, mutable product with nonescaping projected write places.
    pub projected_writes: Option<ProjectedWrites>,
    /// A wildcard declaration evaluates a runtime aggregate before discarding it.
    pub discarded_aggregates: Option<DiscardedAggregates>,
    /// A direct exclusive reference can update its single, proven local target.
    pub exclusive_alias: Option<ExclusiveAlias>,
    /// Childless item declarations outside executable control flow have no runtime effects.
    #[serde(default)]
    pub inert_items: bool,
    /// Permitted direct projections from fully evaluated aggregates.
    #[serde(default)]
    pub projections: std::collections::BTreeSet<String>,
    /// Exact numeric addresses through casts between unsigned integers and thin raw pointers.
    pub address_transfer: Option<AddressTransfer>,
    /// Byte-level states of fixed-layout values read back as primitives.
    pub byte_states: Option<ByteStates>,
    /// How many times a repeat evaluates an operand that is a constant.
    pub repeat_demand: Option<RepeatDemand>,
}

impl PureExpressions {
    fn validate_addresses(&self) -> Result<(), String> {
        if let Some(states) = &self.byte_states {
            states.validate(self)?;
        }
        match &self.address_transfer {
            Some(transfer) => transfer.validate(self),
            None => Ok(()),
        }
    }

    fn validate_repeats(&self) -> Result<(), String> {
        match &self.repeat_demand {
            Some(demand) => demand.validate(self),
            None => Ok(()),
        }
    }

    /// The accesses and the constants share the proof of what is reached with the outcomes.
    fn validate_accesses(&self, namespace: &str) -> Result<(), String> {
        let (accesses, constants) = (&self.element_accesses, &self.required_constants);
        let Some(outcomes) = &self.integer_outcomes else {
            return match (accesses, constants) {
                (None, None) => Ok(()),
                _ => Err("accesses and constants need the integer outcomes".into()),
            };
        };
        if let Some(accesses) = accesses {
            accesses.validate(namespace)?;
        }
        match constants {
            Some(constants) => constants.validate(outcomes),
            None => Ok(()),
        }
    }
}

/// The producer links sum constructors to their variant and nominal declarations.
/// Each listed library type has one empty variant and one variant containing its
/// sole type argument. Only the declaration links distinguish their identities.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SumConstructors {
    pub identity: String,
    pub nominal: String,
    pub variant: String,
    pub single_payload: std::collections::BTreeSet<String>,
}

/// Declaration roles for a certified library sum with a single tuple payload.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuplePayloads {
    pub kind: String,
    pub empty: String,
    pub occupied: String,
}

/// Typed bottom coercion and the synthetic false arm of a pre-test loop.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StructuredControl {
    /// Ordered conjunctions bind a successful pattern only in their true continuation.
    #[serde(default)]
    pub guarded_patterns: bool,
    /// A refutable declaration branches to a return when its pattern fails.
    #[serde(default)]
    pub conditional_bindings: bool,
    /// A directly reassigned single-payload local can supply a loop condition.
    #[serde(default)]
    pub local_sum_guards: bool,
    /// A successful tuple alternative may return its binding from a pre-test loop.
    #[serde(default)]
    pub tuple_guard_returns: bool,
    /// A failed guard dispatches to the next ordered tuple case, then to default.
    #[serde(default)]
    pub tuple_guard_retries: bool,
    pub modifiers: std::collections::BTreeSet<String>,
    pub bottom_coercion: String,
    pub while_lowering: String,
}

/// Direct calls to functions with a closed body and by-value scalar parameters.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeafCalls {
    pub modifiers: std::collections::BTreeSet<String>,
    pub bottom_coercion: String,
}

/// Per-node payload names in the producer's registered observation table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeObservations {
    pub extension: String,
    /// Exact declaration tag for a resolved cast of a unit constructor.
    pub discriminant: Option<String>,
    pub pattern_literal: String,
    pub binary_literal: String,
    pub type_layout: String,
    /// Ordered input, omission and temporary links for positional assignment.
    pub assignment_transfers: Option<String>,
}

/// A local sum's distinct scalar payloads and exact unsigned tag widths in bits.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaggedPayloads {
    pub nominal: String,
    pub unsigned: BTreeMap<String, u8>,
}

/// Closed product initializers, disjoint field identities and explicit rest positions.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldPatterns {
    pub fields: String,
    pub sequence_rest: String,
    pub identity: String,
    pub kind: String,
    pub product: String,
    pub overlay: String,
    pub product_constructor: String,
    pub variant_constructor: String,
}

/// Opt in only when the escape bit records a write crossing the reference
/// root. The borrow itself must have a separate nonescaping place.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExclusiveAlias {
    pub modifiers: std::collections::BTreeSet<String>,
    pub reference_mode: String,
    pub borrow_modifier: String,
    pub dereference: String,
}

/// A runtime repeat evaluates its single initializer once at every fixed length.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscardedAggregates {
    pub modifiers: std::collections::BTreeSet<String>,
    pub runtime_repeat: String,
}

/// The producer identifies disjoint record fields through a declaration fact.
/// The configured kind excludes storage with overlapping members.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectedWrites {
    /// Primitive compound updates evaluate the complete RHS before selecting the slot.
    #[serde(default)]
    pub indexed_compound: bool,
    pub modifiers: std::collections::BTreeSet<String>,
    pub identity: String,
    pub declaration_kind: String,
    pub disjoint_record: String,
    /// Built-in load through a shared binding of a fresh disjoint field.
    pub shared_field_read: Option<String>,
}

/// Concrete target measurements and the static operations that select them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutQueries {
    pub facts: String,
    pub size: String,
    pub alignment: String,
    /// Measure a sized value through an identity reborrow of a shared reference.
    pub borrowed_size: Option<String>,
}

/// A pointer to a fixed sequence acquires its element count on unsizing.
/// Casting between these slice pointers preserves that count, even when
/// element widths differ. The length query observes only the metadata.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliceMetadata {
    pub length: String,
    pub count_type: String,
    pub slice_type: String,
    pub cast: String,
    pub borrow: String,
    pub repeat: String,
}

/// Shared byte views of decoded literals and their standard operations.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByteReads {
    pub byte_constants: String,
    pub text_type: String,
    pub terminated_type: String,
    pub text_length: String,
    pub text_bytes: String,
    pub sequence_length: String,
    pub without_terminator: String,
    pub with_terminator: String,
}

/// Independent named outputs declared by opaque operations. Only the
/// producer knows which identities denote the same resource.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceProfile {
    pub producer: ProducerContract,
    pub extension: String,
    pub writes: String,
}

/// Trusted roles for the optional extended flow analyses. The capture supplies
/// evidence, never which interpretation of that evidence to use.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowProfile {
    pub producer: ProducerContract,
    pub calls: CallRoles,
    pub iteration: IterationRoles,
    pub communication: CommunicationRoles,
    pub permanent_blocks: String,
    pub blocking_reasons: Vec<String>,
}

/// A language name alone does not establish how a producer encodes operands
/// and transfers. Each optional analysis specifies the revisions it understands.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducerContract {
    name: String,
    versions: std::collections::BTreeSet<String>,
}

impl ProducerContract {
    fn accepts(&self, producer: &crate::cpg::model::Producer) -> bool {
        self.name == producer.name && self.versions.contains(&producer.version)
    }
}

#[derive(Default)]
pub(crate) struct Profiles<'a> {
    pub scalar: Option<&'a ScalarProfile>,
    pub pure_expressions: Option<&'a PureExpressions>,
    pub flow: Option<&'a FlowProfile>,
    pub resources: Option<&'a ResourceProfile>,
    pub storage: Option<&'a crate::cpg::storage::Profile>,
    pub targets: Option<&'a crate::cpg::targets::Profile>,
    pub projected_flow: Option<&'a crate::cpg::flow::ProjectionProfile>,
}

/// Contracts by namespaced operation key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contracts {
    operations: BTreeMap<String, Contract>,
    scalar: BTreeMap<String, ScalarProfile>,
    pure_expressions: BTreeMap<String, PureExpressions>,
    flow: BTreeMap<String, FlowProfile>,
    resources: BTreeMap<String, ResourceProfile>,
    storage: BTreeMap<String, crate::cpg::storage::Profile>,
    targets: BTreeMap<String, crate::cpg::targets::Profile>,
    projected_flow: BTreeMap<String, crate::cpg::flow::ProjectionProfile>,
    stages: BTreeMap<String, Iteration<StageEffect>>,
    consumers: BTreeMap<String, Iteration<ConsumerEffect>>,
    extents: BTreeMap<String, Extent>,
    callables: BTreeMap<String, iteration::Callable>,
    allocations: BTreeMap<String, Allocation>,
    callback_free: BTreeMap<String, CallbackFree>,
    state_callback_free: BTreeMap<String, Vec<StateCallbackFree>>,
    extensions: BTreeMap<String, Extension>,
    loops: BTreeMap<String, LoopForm>,
    operators: BTreeMap<String, OperatorRole>,
    ranges: BTreeMap<String, Vec<RangeForm>>,
    traversals: BTreeMap<String, Traversal>,
}

impl File {
    fn parse(text: &str) -> Result<Self, String> {
        crate::versioned::parse(text, (SCHEMA, "library contract"), |file: &Self| {
            &file.schema
        })
    }
}

/// Operations declared with one role; each may be declared at most once per role.
type Declared<'a, T> = Result<(&'a [String], T), String>;

fn declare<'a, T: Clone>(
    table: &mut BTreeMap<String, T>,
    (namespace, role): (&str, &str),
    declared: impl IntoIterator<Item = Declared<'a, T>>,
) -> Result<(), String> {
    for item in declared {
        let (operations, value) = item?;
        for operation in operations {
            let key = format!("{namespace}:{operation}");
            if table.insert(key.clone(), value.clone()).is_some() {
                return Err(format!("Library operation {key} has two {role} roles"));
            }
        }
    }
    Ok(())
}

fn declare_profile<T: Clone>(
    table: &mut BTreeMap<String, T>,
    (namespace, role): (&str, &str),
    profile: Option<&T>,
) -> Result<(), String> {
    if let Some(profile) = profile
        && table.insert(namespace.into(), profile.clone()).is_some()
    {
        return Err(format!("Duplicate {role} semantics for {namespace}"));
    }
    Ok(())
}

impl Contracts {
    pub fn scalar(&self, namespace: &str) -> Option<&ScalarProfile> {
        self.scalar.get(namespace)
    }

    pub fn pure_expressions(&self, namespace: &str) -> Option<&PureExpressions> {
        self.pure_expressions.get(namespace)
    }

    pub fn flow(&self, namespace: &str) -> Option<&FlowProfile> {
        self.flow.get(namespace)
    }

    pub(crate) fn resources(&self, namespace: &str) -> Option<&ResourceProfile> {
        self.resources.get(namespace)
    }

    pub(crate) fn storage(&self, namespace: &str) -> Option<&crate::cpg::storage::Profile> {
        self.storage.get(namespace)
    }

    pub(crate) fn targets(&self, namespace: &str) -> Option<&crate::cpg::targets::Profile> {
        self.targets.get(namespace)
    }

    pub(crate) fn projected_flow(
        &self,
        namespace: &str,
    ) -> Option<&crate::cpg::flow::ProjectionProfile> {
        self.projected_flow.get(namespace)
    }

    /// Select the same optional analyses for computation and cache invalidation.
    pub(crate) fn profiles(
        &self,
        language: &str,
        producer: &crate::cpg::model::Producer,
    ) -> Profiles<'_> {
        if language != producer.namespace {
            return Profiles::default();
        }
        Profiles {
            scalar: self
                .scalar(language)
                .filter(|p| p.producer.accepts(producer)),
            pure_expressions: self
                .pure_expressions(language)
                .filter(|p| p.producer.accepts(producer)),
            flow: self.flow(language).filter(|p| p.producer.accepts(producer)),
            resources: self
                .resources(language)
                .filter(|p| p.producer.accepts(producer)),
            storage: self
                .storage(language)
                .filter(|p| p.producer.accepts(producer)),
            targets: self
                .targets(language)
                .filter(|p| p.producer.accepts(producer)),
            projected_flow: self
                .projected_flow(language)
                .filter(|p| p.producer.accepts(producer)),
        }
    }

    /// The contracts compiled into the engine.
    pub fn embedded() -> &'static Self {
        static CONTRACTS: OnceLock<Contracts> = OnceLock::new();
        CONTRACTS.get_or_init(|| {
            Self::parse_all(EMBEDDED).expect("embedded library contracts are valid")
        })
    }

    /// Contract files merged into one table; an operation may be declared only once.
    pub fn parse_all(files: &[&str]) -> Result<Self, String> {
        let mut contracts = Self::default();
        for text in files {
            contracts.extend(text)?;
        }
        // Certifying a call callback-free would discard a callable another role says it runs.
        let handed = contracts
            .callback_free
            .keys()
            .find(|operation| contracts.handed(operation).is_some());
        if let Some(operation) = handed {
            return Err(format!(
                "Operation {operation} is callback-free and runs a callable it's handed"
            ));
        }
        Ok(contracts)
    }

    fn extend(&mut self, text: &str) -> Result<(), String> {
        let file = File::parse(text)?;

        self.extend_operations(&file)?;
        self.extend_resources(&file)?;
        self.extend_roles(&file)
    }

    fn extend_resources(&mut self, file: &File) -> Result<(), String> {
        let resources = (file.namespace.as_str(), "resources");
        declare_profile(&mut self.resources, resources, file.resources.as_ref())?;
        let targets = (file.namespace.as_str(), "targets");
        declare_profile(&mut self.targets, targets, file.targets.as_ref())?;
        self.extend_storage(file)
    }

    fn extend_profiles(&mut self, file: &File) -> Result<(), String> {
        let ns = file.namespace.as_str();
        declare_profile(&mut self.scalar, (ns, "scalar"), file.scalar.as_ref())?;
        declare_profile(&mut self.flow, (ns, "flow"), file.flow.as_ref())?;
        self.extend_places(file)
    }

    /// What a producer says of storage: what changes it, and which of its parts are apart.
    fn extend_places(&mut self, file: &File) -> Result<(), String> {
        let ns = file.namespace.as_str();
        let projected = file.projected_flow.as_ref();
        if let Some(captures) = projected.and_then(|profile| profile.captures.as_ref()) {
            captures.validate()?;
        }
        declare_profile(&mut self.projected_flow, (ns, "projected_flow"), projected)?;
        declare_profile(&mut self.storage, (ns, "storage"), file.storage.as_ref())
    }

    /// The rules for pure expressions, once each one fits the others.
    fn extend_expressions(&mut self, file: &File) -> Result<(), String> {
        let ns = file.namespace.as_str();
        let role = (ns, "pure_expressions");
        let pure = file.pure_expressions.as_ref();
        if let Some(profile) = pure
            && let Some(conversion) = &profile.reinterpretation
        {
            conversion.validate(profile)?;
        }
        if let Some(profile) = pure
            && let Some(local) = &profile.local_initialization
        {
            local.validate(profile)?;
        }
        if let Some(profile) = pure
            && let Some(reads) = &profile.argument_reads
        {
            reads.validate(profile, ns)?;
        }
        if let Some(profile) = pure
            && let Some(intervals) = &profile.interval_membership
        {
            intervals.validate(profile, ns)?;
        }
        if let Some(profile) = pure
            && let Some(outcomes) = &profile.integer_outcomes
        {
            outcomes.validate()?;
        }
        if let Some(profile) = pure {
            profile.validate_accesses(ns)?;
            profile.validate_addresses()?;
            profile.validate_repeats()?;
        }
        declare_profile(&mut self.pure_expressions, role, pure)
    }

    fn extend_operations(&mut self, file: &File) -> Result<(), String> {
        self.extend_profiles(file)?;
        self.extend_expressions(file)?;
        let namespace = file.namespace.as_str();
        let steps = file.contract.iter().map(|entry| {
            let contract = Contract {
                steps: entry.steps.clone(),
                basis: entry.basis.clone(),
            };
            Ok((&entry.operations[..], contract))
        });
        declare(&mut self.operations, (namespace, "step"), steps)
    }

    fn extend_storage(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        let extents = file
            .extent
            .iter()
            .map(|entry| Ok((&entry.operations[..], entry.extent())));
        declare(&mut self.extents, (namespace, "extent"), extents)?;
        let allocations = file.allocation.iter();
        let allocations = allocations.map(|entry| Ok((&entry.operations[..], entry.allocation()?)));
        declare(
            &mut self.allocations,
            (namespace, "allocation"),
            allocations,
        )
    }

    fn extend_roles(&mut self, file: &File) -> Result<(), String> {
        self.extend_language(file)?;
        self.extend_invocations(file)?;
        self.extend_iteration(file)
    }

    /// The roles a file gives the language's own extension nodes, then the forms it gives its
    /// loops and operators.
    fn extend_language(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        let extensions = file
            .extension
            .iter()
            .map(|entry| Ok((&entry.extensions[..], entry.extension(namespace)?)));
        declare(&mut self.extensions, (namespace, "extension"), extensions)?;
        self.extend_forms(file)
    }

    fn extend_invocations(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        let roles = file
            .callback_free
            .iter()
            .map(|entry| Ok((&entry.operations[..], entry.callback_free()?)));
        declare(&mut self.callback_free, (namespace, "callback-free"), roles)?;
        state::declare(
            &mut self.state_callback_free,
            namespace,
            &file.state_callback_free,
        )
    }

    /// The forms a file gives the language's loops whose guard is in their body and its calls
    /// that make ranges, and the roles it gives the language's own operators.
    fn extend_forms(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        self.extend_sources(file)?;
        let loops = file
            .loops
            .iter()
            .map(|entry| Ok((&entry.kinds[..], entry.form())));
        declare(&mut self.loops, (namespace, "loop"), loops)?;
        let operators = file
            .operator
            .iter()
            .map(|entry| Ok((&entry.operators[..], entry.role)));
        declare(&mut self.operators, (namespace, "operator"), operators)
    }

    /// The calls a file says make a range of integers, or traverse one of their arguments.
    fn extend_sources(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        let ranges = file
            .range
            .iter()
            .map(|entry| Ok((&entry.operations[..], entry.forms()?)));
        declare(&mut self.ranges, (namespace, "range"), ranges)?;
        let traversals = file
            .traversal
            .iter()
            .map(|entry| Ok((&entry.operations[..], entry.traversal()?)));
        declare(&mut self.traversals, (namespace, "traversal"), traversals)
    }

    fn extend_iteration(&mut self, file: &File) -> Result<(), String> {
        let namespace = file.namespace.as_str();
        let stages = file
            .stage
            .iter()
            .map(|entry| Ok((&entry.operations[..], entry.iteration()?)));
        declare(&mut self.stages, (namespace, "stage"), stages)?;

        let consumers = file.consumer.iter();
        let consumers = consumers.map(|entry| Ok((&entry.operations[..], entry.iteration()?)));
        declare(&mut self.consumers, (namespace, "consumer"), consumers)?;

        let callables = file.callable.iter();
        let callables = callables.map(|entry| Ok((&entry.operations[..], entry.callable()?)));
        declare(&mut self.callables, (namespace, "callable"), callables)
    }

    /// How an operation runs what it's handed, whichever role says so: a stage or a consumer
    /// runs its callback once per item, and a callable member runs one of its own for the call.
    /// An operation with one of these roles has no effect of its own, so every reader of what a
    /// library call runs asks here: runtime bounds, effect classes and the dependence graph.
    pub fn handed(&self, operation: &str) -> Option<Handed<'_>> {
        let stage = self.stages.get(operation).map(|role| &role.callback);
        let consumer = self.consumers.get(operation).map(|role| &role.callback);
        let per_item = stage.or(consumer).map(|callback| Handed {
            callbacks: callback.as_slice(),
            runs: Runs::PerItem,
        });
        let callable = self.callables.get(operation).map(|role| Handed {
            callbacks: &role.callbacks,
            runs: role.runs,
        });
        callable.or(per_item)
    }

    /// The adapter role of an operation that transforms a traversal's items.
    pub fn stage(&self, operation: &str) -> Option<&Iteration<StageEffect>> {
        self.stages.get(operation)
    }

    /// The role of an operation that drives a traversal to completion or a stop.
    pub fn consumer(&self, operation: &str) -> Option<&Iteration<ConsumerEffect>> {
        self.consumers.get(operation)
    }

    /// What an operation measures about its receiver's extent.
    pub fn extent(&self, operation: &str) -> Option<&Extent> {
        self.extents.get(operation)
    }

    /// What native storage an operation returns; this declares neither callback nor step cost.
    pub fn allocation(&self, operation: &str) -> Option<&Allocation> {
        self.allocations.get(operation)
    }

    /// Conditions under which a call invokes no workspace code of its own.
    /// This declares neither costs, purity, nor how a handed callable runs.
    pub fn callback_free(&self, operation: &str) -> Option<&CallbackFree> {
        self.callback_free.get(operation)
    }

    /// Exact standard receiver families whose selected parameterless interface method
    /// invokes no workspace code. This declares no cost, extent, purity or callback role.
    pub fn state_callback_free(&self, operation: &str) -> &[StateCallbackFree] {
        self.state_callback_free
            .get(operation)
            .map_or(&[], Vec::as_slice)
    }

    /// Where each arity of a call that makes a range of integers holds its bounds, such as
    /// `py:range.__new__`'s.
    pub fn range(&self, operation: &str) -> Option<&[RangeForm]> {
        self.ranges.get(operation).map(Vec::as_slice)
    }

    /// Which argument a call that yields one item per item of it traverses, such as
    /// `py:enumerate.__new__`'s first.
    pub fn traversal(&self, operation: &str) -> Option<&Traversal> {
        self.traversals.get(operation)
    }

    /// The form of a loop by the frontend's original kind of it, such as `cxx:DoStmt`.
    pub fn loop_form(&self, kind: &str) -> Option<&LoopForm> {
        self.loops.get(kind)
    }

    /// Whether a language's own operator, such as `cxx:comma`, evaluates its operands in order
    /// and has the value of the last.
    pub fn sequence(&self, operator: &str) -> bool {
        matches!(self.operators.get(operator), Some(OperatorRole::Sequence))
    }

    /// How runtime bounds lower a node of a registered extension, such as `py:dict`.
    pub fn extension(&self, extension: &str) -> Option<&Extension> {
        self.extensions.get(extension)
    }

    pub fn get(&self, operation: &str) -> Option<&Contract> {
        self.operations.get(operation)
    }

    pub fn len(&self) -> usize {
        self.operations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
            && self.scalar.is_empty()
            && self.pure_expressions.is_empty()
            && self.flow.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(body: &str) -> String {
        format!("schema = \"{SCHEMA}\"\nnamespace = \"t\"\n{body}")
    }

    #[test]
    fn semantics_require_an_unambiguous_contract() {
        for role in ["scalar", "flow", "pure_expressions"] {
            let profiles = EMBEDDED
                .iter()
                .find(|text| text.contains(&format!("[{role}]")))
                .unwrap();
            let mut data: toml::Table = toml::from_str(profiles).unwrap();
            // Move qualified keys together with the profile into the test namespace.
            let prefix = format!("{}:", data["namespace"].as_str().unwrap());
            let profile = file(
                &toml::to_string(&toml::Table::from_iter([(
                    role.to_owned(),
                    data.remove(role).unwrap(),
                )]))
                .unwrap(),
            )
            .replace(&prefix, "t:");
            assert!(!Contracts::parse_all(&[&profile]).unwrap().is_empty());
            let error = Contracts::parse_all(&[&profile, &profile]).unwrap_err();
            assert_eq!(error, format!("Duplicate {role} semantics for t"));
        }
    }

    const PURE: &str = r#"
[pure_expressions]
producer = { name = "example", versions = ["1"] }
types = ["t:word"]
operators = ["add"]
casts = []
"#;

    #[test]
    fn pure_expressions_require_a_known_producer_and_version() {
        let contracts = Contracts::parse_all(&[&file(PURE)]).unwrap();
        let accepted = |name: &str, version: &str, namespace: &str| {
            let producer = crate::cpg::model::Producer {
                name: name.into(),
                version: version.into(),
                namespace: namespace.into(),
                revision: None,
            };
            contracts
                .profiles("t", &producer)
                .pure_expressions
                .is_some()
        };
        assert!(accepted("example", "1", "t"));
        assert!(!accepted("other", "1", "t"));
        assert!(!accepted("example", "2", "t"));
        assert!(!accepted("example", "1", "other"));
    }

    #[test]
    fn only_the_rust_profile_promises_a_record_update_base() {
        let contracts = Contracts::embedded();
        let base = |namespace: &str| {
            contracts
                .pure_expressions(namespace)
                .map(|profile| profile.record_update_base)
        };
        assert_eq!(base("rust"), Some(true));
        for namespace in ["go", "cxx", "py"] {
            assert_ne!(base(namespace), Some(true), "{namespace}");
        }
        let parsed = Contracts::parse_all(&[&file(PURE)]).unwrap();
        assert!(!parsed.pure_expressions("t").unwrap().record_update_base);
    }

    #[test]
    fn only_the_rust_profile_keeps_nested_records() {
        let contracts = Contracts::embedded();
        let nested = |namespace: &str| {
            contracts
                .pure_expressions(namespace)
                .map(|profile| profile.nested_records)
        };
        assert_eq!(nested("rust"), Some(true));
        for namespace in ["go", "cxx", "py"] {
            assert_ne!(nested(namespace), Some(true), "{namespace}");
        }
        let parsed = Contracts::parse_all(&[&file(PURE)]).unwrap();
        assert!(!parsed.pure_expressions("t").unwrap().nested_records);
    }

    #[test]
    fn representation_domains_must_match_the_scalar_profile() {
        let conversion = r#"
[pure_expressions.reinterpretation]
operation = "t:read"
identity = "std.read"
[pure_expressions.reinterpretation.domains]
"t:word" = {kind="char", bits=8, ranges=[[0,2],[4,8]]}
"#;
        let text = format!("{PURE}{conversion}");
        assert!(Contracts::parse_all(&[&file(&text)]).is_ok());
        for malformed in [
            conversion.replace("t:word", "t:missing"),
            conversion.replace("bits=8", "bits=0"),
            conversion.replace("bits=8", "bits=128"),
            conversion.replace("[4,8]", "[2,8]"),
            conversion.replace("[4,8]", "[4,256]"),
            conversion.replace("[4,8]", "[4,3]"),
            conversion.replace("[[0,2],[4,8]]", "[]"),
            conversion.replace("char", "integer"),
            conversion.replace("char", "pointer"),
        ] {
            assert!(Contracts::parse_all(&[&file(&format!("{PURE}{malformed}"))]).is_err());
        }
    }

    #[test]
    fn pure_expressions_reject_missing_or_unknown_fields() {
        for malformed in [
            PURE.replace("casts = []", ""),
            PURE.replace("operators", "operations"),
            PURE.replace("producer", "frontend"),
            format!("{PURE}default_all = true"),
        ] {
            assert!(Contracts::parse_all(&[&file(&malformed)]).is_err());
        }
    }

    #[test]
    fn embedded_contracts_key_operations_by_namespace() {
        let contracts = Contracts::embedded();
        assert!(!contracts.is_empty());
        let get = contracts
            .get("rust:BTreeMap.get")
            .expect("B-tree lookup contract");
        assert_eq!(get.steps, Steps::Log(Box::new(Steps::Size(0))));
        assert!(get.basis.contains("logarithmic"));
        assert_eq!(
            contracts.get("rust:Vec.len").unwrap().steps,
            Steps::Const(1)
        );
        assert!(contracts.get("BTreeMap.get").is_none());
        assert!(contracts.get("rust:Vec.push").is_none());
    }

    #[test]
    fn cxx_contracts_are_keyed_by_the_library_class() {
        let contracts = Contracts::embedded();
        let find = contracts.get("cxx:map.find").expect("tree lookup contract");
        assert_eq!(find.steps, Steps::Log(Box::new(Steps::Size(0))));
        assert_eq!(
            contracts.get("cxx:vector.size").unwrap().steps,
            Steps::Const(1)
        );
        // Growth can reallocate, and a hash lookup's worst case isn't its average.
        assert!(contracts.get("cxx:vector.push_back").is_none());
        assert!(contracts.get("cxx:unordered_map.find").is_none());
    }

    #[test]
    fn contract_files_are_validated() {
        let entry = "[[contract]]\nbasis = \"b\"\nsteps = { Const = 1 }\noperations = [\"T.f\"]\n";
        let one = Contracts::parse_all(&[&file(entry)]).unwrap();
        assert_eq!(one.len(), 1);
        assert!(one.get("t:T.f").is_some());

        let twice = Contracts::parse_all(&[&file(entry), &file(entry)]).unwrap_err();
        assert_eq!(twice, "Library operation t:T.f has two step roles");
        let schema = Contracts::parse_all(&["schema = \"x\"\nnamespace = \"t\"\ncontract = []"]);
        assert_eq!(schema.unwrap_err(), "Unsupported library contract schema x");
        let unknown = file(&entry.replace("basis", "cost = 1\nbasis"));
        assert!(Contracts::parse_all(&[&unknown]).is_err());
        let malformed = file(&entry.replace("{ Const = 1 }", "{ Square = 0 }"));
        assert!(Contracts::parse_all(&[&malformed]).is_err());
    }

    #[test]
    fn embedded_contracts_declare_iteration_roles() {
        let contracts = Contracts::embedded();
        let map = contracts.stage("rust:Iterator.map").expect("map stage");
        assert_eq!(
            (map.effect, map.arity, map.callback),
            (StageEffect::Map, 1, Some(0))
        );
        let skip = contracts.stage("rust:Iterator.skip").unwrap();
        assert_eq!((skip.effect, skip.callback), (StageEffect::Skip, None));

        let fold = contracts
            .consumer("rust:Iterator.fold")
            .expect("fold consumer");
        assert_eq!(
            (fold.effect, fold.arity, fold.callback),
            (ConsumerEffect::Each, 2, Some(1))
        );
        let collect = &contracts
            .consumer("rust:Iterator.collect")
            .unwrap()
            .dispatch;
        assert_eq!(collect.standard, [Dispatched::Item, Dispatched::Generic(1)]);
        let agnostic = collect.item_agnostic.as_ref().unwrap();
        assert_eq!(agnostic.generic, 1);
        assert!(agnostic.types.iter().any(|ty| ty == "Vec"));

        let len = contracts.extent("rust:slice.len").expect("slice length");
        assert_eq!(len.role, ExtentRole::Length);
        assert!(len.basis.contains("entry count"));
        let iter = contracts.extent("rust:slice.iter").unwrap();
        assert_eq!(iter.role, ExtentRole::Traversal);
        // Roles are separate tables: a stage is not a consumer, nor a bare member name.
        assert!(contracts.consumer("rust:Iterator.map").is_none());
        assert!(contracts.stage("Iterator.map").is_none());
        assert!(contracts.extent("rust:Vec.iter").is_none());
    }

    #[test]
    fn iteration_roles_are_validated() {
        let stage = "[[stage]]\nbasis = \"b\"\neffect = \"Map\"\narity = 1\ncallback = 0\noperations = [\"I.map\"]\n";
        let one = Contracts::parse_all(&[&file(stage)]).unwrap();
        assert_eq!(one.stage("t:I.map").unwrap().basis, "b");
        let twice = Contracts::parse_all(&[&file(stage), &file(stage)]).unwrap_err();
        assert_eq!(twice, "Library operation t:I.map has two stage roles");

        let missing = file(&stage.replace("callback = 0\n", ""));
        assert_eq!(
            Contracts::parse_all(&[&missing]).unwrap_err(),
            "Iteration effect Map with arity 1 has callback None"
        );
        let outside = file(&stage.replace("callback = 0", "callback = 1"));
        assert!(Contracts::parse_all(&[&outside]).is_err());
        let consumer = "[[consumer]]\nbasis = \"b\"\neffect = \"Drain\"\ncallback = 0\noperations = [\"I.sum\"]\n";
        let drained = Contracts::parse_all(&[&file(consumer)]).unwrap_err();
        assert_eq!(
            drained,
            "Iteration effect Drain with arity 0 has callback Some(0)"
        );
        let unknown = file(&stage.replace("arity", "cost = 1\narity"));
        assert!(Contracts::parse_all(&[&unknown]).is_err());

        let extent = "[[extent]]\nbasis = \"b\"\nrole = \"Length\"\noperations = [\"V.len\"]\n";
        let extents = Contracts::parse_all(&[&file(extent), &file(extent)]).unwrap_err();
        assert_eq!(extents, "Library operation t:V.len has two extent roles");
        let role = file(&extent.replace("Length", "Capacity"));
        assert!(Contracts::parse_all(&[&role]).is_err());
    }

    #[test]
    fn a_role_says_how_an_operation_runs_what_it_is_handed() {
        let contracts = Contracts::embedded();
        let handed = |operation: &str, callbacks: &'static [u32], runs| {
            assert_eq!(
                contracts.handed(operation),
                Some(Handed { callbacks, runs }),
                "{operation}"
            );
        };
        handed("rust:Iterator.map", &[0], Runs::PerItem);
        handed("rust:Iterator.fold", &[1], Runs::PerItem);
        handed("rust:Iterator.count", &[], Runs::PerItem);
        handed("rust:Option.map", &[0], Runs::AtMostOnce);
        handed("rust:Option.map_or", &[1], Runs::AtMostOnce);
        // One run for the call, of one of the two it's handed.
        handed("rust:Option.map_or_else", &[0, 1], Runs::AtMostOnce);
        handed("rust:Result.map_or_else", &[0, 1], Runs::AtMostOnce);
        // A step contract says what a call costs, not what it runs.
        assert_eq!(contracts.handed("rust:Vec.len"), None);
    }

    #[test]
    fn a_callback_free_operation_runs_no_callable_it_is_handed() {
        let callable = "[[callable]]\nbasis = \"b\"\nruns = \"AtMostOnce\"\narity = 1\ncallbacks = [0]\noperations = [\"O.map\"]\n";
        let free = "[[callback_free]]\nbasis = \"b\"\nform = \"Member\"\narity = 1\ncleanup_free = []\ntypes = [{ argument = 0, keys = [\"t:O\"] }]\noperations = [\"O.map\"]\n";
        assert!(Contracts::parse_all(&[&file(callable)]).is_ok());
        assert!(Contracts::parse_all(&[&file(free)]).is_ok());
        // In one file or in two, the operation would be certified callback-free and its
        // callable discarded.
        let expected = "Operation t:O.map is callback-free and runs a callable it's handed";
        let one = file(&format!("{callable}{free}"));
        assert_eq!(Contracts::parse_all(&[&one]).unwrap_err(), expected);
        let two = Contracts::parse_all(&[&file(callable), &file(free)]).unwrap_err();
        assert_eq!(two, expected);
    }

    #[test]
    fn callable_roles_are_validated() {
        let callable = "[[callable]]\nbasis = \"b\"\nruns = \"AtMostOnce\"\narity = 2\ncallbacks = [0, 1]\noperations = [\"O.map_or_else\"]\n";
        let one = Contracts::parse_all(&[&file(callable)]).unwrap();
        assert_eq!(
            one.handed("t:O.map_or_else"),
            Some(Handed {
                callbacks: &[0, 1],
                runs: Runs::AtMostOnce
            })
        );
        let twice = Contracts::parse_all(&[&file(callable), &file(callable)]).unwrap_err();
        assert_eq!(
            twice,
            "Library operation t:O.map_or_else has two callable roles"
        );

        // Each callable is one of the arguments, named once and in argument order, and a
        // traversal's is a stage's or a consumer's.
        let outside = file(&callable.replace("[0, 1]", "[1, 2]"));
        assert_eq!(
            Contracts::parse_all(&[&outside]).unwrap_err(),
            "Callable role AtMostOnce with arity 2 has callbacks [1, 2]"
        );
        for callbacks in ["[]", "[0, 0]", "[1, 0]"] {
            let misplaced = file(&callable.replace("[0, 1]", callbacks));
            assert!(Contracts::parse_all(&[&misplaced]).is_err(), "{callbacks}");
        }
        let per_item = file(&callable.replace("AtMostOnce", "PerItem"));
        assert!(Contracts::parse_all(&[&per_item]).is_err());
    }

    #[test]
    fn embedded_contracts_give_extensions_their_roles() {
        let contracts = Contracts::embedded();
        let role = |extension: &str| contracts.extension(extension).map(|role| role.implicit);
        assert_eq!(role("py:fstring"), Some(Implicit::Never));
        assert_eq!(role("py:format"), Some(Implicit::Always));
        assert_eq!(role("py:keyword"), Some(Implicit::WithoutMember));
        assert_eq!(role("go:slice"), Some(Implicit::Never));
        assert!(
            contracts
                .extension("py:dict")
                .unwrap()
                .basis
                .contains("hashes")
        );
        let comprehension = contracts.extension("py:comprehension").unwrap();
        assert_eq!(comprehension.lazy.as_deref(), Some("py:lazy"));
        assert!(comprehension.consumed_by.iter().any(|it| it == "py:sum"));
        assert_eq!(comprehension.advanced_by, ["py:next"]);
        assert_eq!(contracts.extension("py:format").unwrap().lazy, None);
        // An assignment to several targets has no role, and roles are keyed by namespace.
        assert_eq!(role("py:assign-chain"), None);
        assert_eq!(role("slice"), None);
        assert!(contracts.get("py:dict").is_none());
    }

    #[test]
    fn extension_roles_are_validated() {
        let extension =
            "[[extension]]\nbasis = \"b\"\nimplicit = \"Always\"\nextensions = [\"e\"]\n";
        let one = Contracts::parse_all(&[&file(extension)]).unwrap();
        assert_eq!(one.extension("t:e").unwrap().implicit, Implicit::Always);
        let twice = Contracts::parse_all(&[&file(extension), &file(extension)]).unwrap_err();
        assert_eq!(twice, "Library operation t:e has two extension roles");
        let unknown = file(&extension.replace("Always", "Sometimes"));
        assert!(Contracts::parse_all(&[&unknown]).is_err());
        // Only a lazy node is consumed where it's made, by the operations its role names.
        let lazy = extension.replace(
            "extensions",
            "lazy = \"l\"\nconsumed_by = [\"f\"]\nextensions",
        );
        let consumed = Contracts::parse_all(&[&file(&lazy)]).unwrap();
        assert_eq!(consumed.extension("t:e").unwrap().consumed_by, ["t:f"]);
        let eager = file(&lazy.replace("lazy = \"l\"\n", ""));
        assert_eq!(
            Contracts::parse_all(&[&eager]).unwrap_err(),
            "Extension role that isn't lazy is consumed by [\"f\"]"
        );
        // So is one an operation advances, running part of it.
        let advanced = lazy.replace("consumed_by", "advanced_by");
        let advanced_role = Contracts::parse_all(&[&file(&advanced)]).unwrap();
        assert_eq!(advanced_role.extension("t:e").unwrap().advanced_by, ["t:f"]);
        let eager = file(&advanced.replace("lazy = \"l\"\n", ""));
        assert_eq!(
            Contracts::parse_all(&[&eager]).unwrap_err(),
            "Extension role that isn't lazy is consumed by [\"f\"]"
        );
    }

    #[test]
    fn control_roles_say_how_an_extension_raises_or_handles() {
        let contracts = Contracts::embedded();
        let control = |extension: &str| contracts.extension(extension).and_then(|r| r.control);
        assert_eq!(control("py:raise"), Some(Control::Throw));
        assert_eq!(control("cxx:throw"), Some(Control::Throw));
        assert_eq!(control("py:assert"), Some(Control::Assert));
        assert_eq!(control("py:with"), Some(Control::With));
        assert_eq!(control("go:defer"), Some(Control::Deferred));
        assert_eq!(control("go:go"), Some(Control::Deferred));
        assert_eq!(control("py:del"), Some(Control::Delete));
        assert_eq!(control("py:compare-chain"), Some(Control::Chain));
        let tried = contracts.extension("py:try").unwrap();
        assert_eq!(tried.control, Some(Control::Try));
        assert_eq!(tried.handlers, ["py:except"]);
        // A handler is an extension of its own, read as what it evaluates.
        let except = contracts.extension("py:except").unwrap();
        assert_eq!((except.control, except.implicit), (None, Implicit::Never));
        assert!(contracts.extension("cxx:try").unwrap().handlers.is_empty());
    }

    #[test]
    fn control_roles_are_validated() {
        let tried = "[[extension]]\nbasis = \"b\"\ncontrol = \"Try\"\nhandlers = [\"h\"]\nextensions = [\"t\"]\n";
        let one = Contracts::parse_all(&[&file(tried)]).unwrap();
        assert_eq!(one.extension("t:t").unwrap().handlers, ["t:h"]);
        // Only a try has handlers, and a control role runs no operation of its own.
        let thrown = file(&tried.replace("Try", "Throw"));
        assert_eq!(
            Contracts::parse_all(&[&thrown]).unwrap_err(),
            "Extension role Never with control Some(Throw) has handlers [\"h\"]"
        );
        let operating = file(&tried.replace("handlers", "implicit = \"Always\"\nhandlers"));
        assert!(Contracts::parse_all(&[&operating]).is_err());
    }

    #[test]
    fn loop_forms_and_operator_roles_are_keyed_by_namespace() {
        let contracts = Contracts::embedded();
        let form = contracts
            .loop_form("cxx:DoStmt")
            .expect("do statement form");
        assert_eq!(form.guard, Guard::Last);
        assert!(form.basis.contains("continue goes to the test"));
        assert!(contracts.sequence("cxx:comma"));
        assert!(contracts.loop_form("DoStmt").is_none());
        assert!(!contracts.sequence("comma"));

        let forms = "[[loop]]\nbasis = \"b\"\nguard = \"Last\"\nkinds = [\"D\"]\n[[operator]]\nbasis = \"b\"\nrole = \"Sequence\"\noperators = [\"c\"]\n";
        let one = Contracts::parse_all(&[&file(forms)]).unwrap();
        assert_eq!(one.loop_form("t:D").unwrap().guard, Guard::Last);
        assert!(one.sequence("t:c"));
        let twice = Contracts::parse_all(&[&file(forms), &file(forms)]).unwrap_err();
        assert_eq!(twice, "Library operation t:D has two loop roles");
        let guard = file(&forms.replace("Last", "First"));
        assert!(Contracts::parse_all(&[&guard]).is_err());
    }

    #[test]
    fn range_and_traversal_roles_say_what_a_loop_counts() {
        let contracts = Contracts::embedded();
        let forms = contracts.range("py:range.__new__").expect("range forms");
        assert_eq!(forms.len(), 3);
        assert_eq!(
            forms[0],
            RangeForm {
                arity: 1,
                start: None,
                stop: 0,
                step: None
            }
        );
        let enumerate = contracts
            .traversal("py:enumerate.__new__")
            .expect("enumerate");
        assert_eq!(
            (enumerate.over, enumerate.arities.as_slice()),
            (0, &[1, 2][..])
        );
        assert!(contracts.traversal("py:sorted").is_none());
        assert!(contracts.range("range.__new__").is_none());

        let roles = "[[range]]\nbasis = \"b\"\nforms = [{ arity = 2, start = 0, stop = 1 }]\noperations = [\"r\"]\n[[traversal]]\nbasis = \"b\"\narities = [1]\nover = 0\noperations = [\"t\"]\n";
        let one = Contracts::parse_all(&[&file(roles)]).unwrap();
        assert_eq!(one.range("t:r").unwrap()[0].start, Some(0));
        assert_eq!(one.traversal("t:t").unwrap().over, 0);
        let twice = Contracts::parse_all(&[&file(roles), &file(roles)]).unwrap_err();
        assert_eq!(twice, "Library operation t:r has two range roles");
        // Each form names distinct arguments of its own arity, once per arity.
        for forms in [
            "[{ arity = 2, start = 1, stop = 1 }]",
            "[{ arity = 1, stop = 1 }]",
            "[{ arity = 1, stop = 0 }, { arity = 1, stop = 0 }]",
            "[]",
        ] {
            let malformed = file(&roles.replace("[{ arity = 2, start = 0, stop = 1 }]", forms));
            assert!(Contracts::parse_all(&[&malformed]).is_err(), "{forms}");
        }
        let outside = file(&roles.replace("over = 0", "over = 1"));
        assert_eq!(
            Contracts::parse_all(&[&outside]).unwrap_err(),
            "Traversal role over 1 has arities [1]"
        );
    }

    #[test]
    fn an_extent_role_can_name_the_receiver_kinds_it_holds_for() {
        let contracts = Contracts::embedded();
        let items = contracts
            .extent("py:dict.items")
            .expect("dict items traversal");
        assert_eq!(
            (items.role, items.receiver.as_slice()),
            (ExtentRole::Traversal, &["map".to_string()][..])
        );
        assert!(
            contracts
                .extent("rust:slice.iter")
                .unwrap()
                .receiver
                .is_empty()
        );
        let extent = "[[extent]]\nbasis = \"b\"\nrole = \"Length\"\nreceiver = [\"set\"]\noperations = [\"S.len\"]\n";
        let one = Contracts::parse_all(&[&file(extent)]).unwrap();
        assert_eq!(one.extent("t:S.len").unwrap().receiver, ["set"]);
    }

    #[test]
    fn steps_instantiate_with_argument_sizes() {
        let steps = Steps::Add(vec![
            Steps::Mul(vec![Steps::Size(1), Steps::Log(Box::new(Steps::Size(0)))]),
            Steps::Max(vec![Steps::Const(2), Steps::Size(1)]),
            Steps::Log(Box::new(Steps::Const(8))),
        ]);
        let mut size = |index: u32| Ok::<_, ()>(Bound::Input(format!("s{index}")));
        let bound = steps.instantiate(&mut size).unwrap();
        assert_eq!(bound.to_string(), "s1 * log(s0) + max(2, s1) + 4");

        let mut missing = |index: u32| Err::<Bound, _>(index);
        assert_eq!(Steps::Size(3).instantiate(&mut missing), Err(3));
    }
}

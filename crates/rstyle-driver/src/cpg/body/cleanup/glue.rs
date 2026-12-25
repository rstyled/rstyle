//! Read the release order inside one value from the compiler's own drop glue.
//! A drop of a whole value is one step in the body of a function. The glue of
//! its type calls the own destructor and then drops each part. The array glue
//! hands its elements to the slice glue, which counts through them.
//! Any other step in the glue leaves the value without an order.

use super::{Held, Path, Step, join, owners};
use rustc_abi::VariantIdx;
use rustc_middle::mir::{
    BasicBlock, BinOp, Body, BorrowKind, CastKind, Local, Operand, Place, ProjectionElem,
    RawPtrKind, Rvalue, START_BLOCK, Statement, StatementKind, TerminatorKind, UnOp,
};
use rustc_middle::ty::adjustment::PointerCoercion;
use rustc_middle::ty::{self, Instance, Ty, TyCtxt, consts::ConstExt};
use rustc_span::Spanned;
use std::collections::HashMap;

/// More blocks than the glue of any supported value runs through.
const LIMIT: usize = 1024;

/// What the glue releases next.
#[derive(Clone, Copy)]
enum Released {
    Own,
    Part(Step),
}

/// What a local of the glue stands for. A place is known by the pointer to it.
#[derive(Clone, Copy)]
enum Known {
    Whole,
    Part(Step),
    Number(u128),
}

fn compute(op: BinOp, left: u128, right: u128) -> Option<u128> {
    match op {
        BinOp::Eq => Some(u128::from(left == right)),
        BinOp::Add => left.checked_add(right),
        _ => None,
    }
}

struct Reader<'tcx> {
    tcx: TyCtxt<'tcx>,
    body: &'tcx Body<'tcx>,
    whole: Ty<'tcx>,
    variant: Option<VariantIdx>,
    /// The number of elements behind a slice.
    length: Option<u64>,
    known: HashMap<Local, Known>,
    released: Vec<Released>,
}

fn reader<'tcx>(
    tcx: TyCtxt<'tcx>,
    whole: Ty<'tcx>,
    (variant, length): (Option<VariantIdx>, Option<u64>),
) -> Option<Reader<'tcx>> {
    let body = tcx.instance_mir(Instance::resolve_drop_glue(tcx, whole).def);
    let argument = body.args_iter().next()?;
    (body.arg_count == 1 && body.tainted_by_errors.is_none()).then_some(Reader {
        tcx,
        body,
        whole,
        variant,
        length,
        known: HashMap::from([(argument, Known::Whole)]),
        released: Vec::new(),
    })
}

impl<'tcx> Reader<'tcx> {
    fn operand(&self, operand: &Operand<'tcx>) -> Option<Known> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                self.known.get(&place.as_local()?).copied()
            }
            Operand::Constant(value) => {
                let bits = value.const_.try_to_scalar_int()?.to_bits_unchecked();
                Some(Known::Number(bits))
            }
            _ => None,
        }
    }

    fn number(&self, operand: &Operand<'tcx>) -> Option<u128> {
        match self.operand(operand)? {
            Known::Number(number) => Some(number),
            Known::Whole | Known::Part(_) => None,
        }
    }

    fn element(&self, index: Local) -> Option<Step> {
        let Known::Number(index) = *self.known.get(&index)? else {
            return None;
        };
        let index = u64::try_from(index).ok()?;
        (index < self.length?).then_some(Step::Element(index))
    }

    /// A place behind a known pointer: the whole value or one direct part.
    fn place(&self, place: Place<'tcx>) -> Option<Known> {
        let [ProjectionElem::Deref, inner @ ..] = place.as_ref().projection else {
            return None;
        };
        match (*self.known.get(&place.local)?, inner) {
            (known @ (Known::Whole | Known::Part(_)), []) => Some(known),
            (Known::Whole, &[ProjectionElem::Field(field, _)]) => {
                Some(Known::Part(Step::Field(field)))
            }
            (
                Known::Whole,
                &[
                    ProjectionElem::Downcast(_, variant),
                    ProjectionElem::Field(field, _),
                ],
            ) if self.variant == Some(variant) => Some(Known::Part(Step::Variant(variant, field))),
            (Known::Whole, &[ProjectionElem::Index(index)]) => {
                Some(Known::Part(self.element(index)?))
            }
            _ => None,
        }
    }

    /// The value that selects the arm of the variant that is really there. It is
    /// still the one from the source, because no destructor that could replace it
    /// ran before: `owners::carried` leaves out every such type.
    fn discriminant(&self) -> Option<u128> {
        let adt = self.whole.ty_adt_def().filter(|adt| adt.is_enum())?;
        Some(adt.discriminant_for_variant(self.tcx, self.variant?).val)
    }

    fn value(&self, value: &Rvalue<'tcx>) -> Option<Known> {
        match value {
            Rvalue::Use(operand, _) => self.operand(operand),
            Rvalue::Cast(CastKind::PointerCoercion(PointerCoercion::Unsize, _), operand, _) => {
                self.operand(operand)
            }
            Rvalue::UnaryOp(UnOp::PtrMetadata, operand)
                if matches!(self.operand(operand)?, Known::Whole) =>
            {
                Some(Known::Number(u128::from(self.length?)))
            }
            Rvalue::BinaryOp(op, operands) => {
                let (left, right) = &**operands;
                let result = compute(*op, self.number(left)?, self.number(right)?)?;
                Some(Known::Number(result))
            }
            Rvalue::Discriminant(place) if matches!(self.place(*place)?, Known::Whole) => {
                Some(Known::Number(self.discriminant()?))
            }
            Rvalue::Ref(_, BorrowKind::Mut { .. }, place)
            | Rvalue::RawPtr(RawPtrKind::Mut, place) => self.place(*place),
            _ => None,
        }
    }

    fn statement(&mut self, statement: &Statement<'tcx>) -> Option<()> {
        if matches!(
            statement.kind,
            StatementKind::StorageLive(_) | StatementKind::StorageDead(_) | StatementKind::Nop
        ) {
            return Some(());
        }
        let (target, value) = statement.kind.as_assign()?;
        let value = self.value(value)?;
        self.known.insert(target.as_local()?, value);
        Some(())
    }

    /// Only the own destructor of the value and the glue of the slice behind an
    /// array are called on the whole value.
    fn call(&mut self, callee: Ty<'tcx>, args: &[Spanned<Operand<'tcx>>]) -> Option<()> {
        let ty::FnDef(id, generics) = *callee.kind() else {
            return None;
        };
        let ([arg], [generic]) = (args, generics.no_bound_vars()?.as_slice()) else {
            return None;
        };
        let (Known::Whole, target) = (self.operand(&arg.node)?, generic.as_type()?) else {
            return None;
        };
        if self.tcx.trait_of_assoc(id) == self.tcx.lang_items().drop_trait() {
            (target == self.whole).then_some(())?;
            self.released.push(Released::Own);
            return Some(());
        }
        let glue = Instance::resolve_drop_glue(self.tcx, target);
        let (ty::Array(item, length), ty::Slice(same)) = (self.whole.kind(), target.kind()) else {
            return None;
        };
        (glue.def_id() == id && item == same).then_some(())?;
        let length = length.try_to_target_usize(self.tcx)?;
        let elements = reader(self.tcx, target, (None, Some(length)))?.steps()?;
        self.released.extend(elements);
        Some(())
    }

    /// One step of the normal path. It releases at most one part.
    fn follow(&mut self, step: &TerminatorKind<'tcx>) -> Option<BasicBlock> {
        match step {
            TerminatorKind::Goto { target } => Some(*target),
            TerminatorKind::SwitchInt { discr, targets } => {
                Some(targets.target_for_value(self.number(discr)?))
            }
            TerminatorKind::Drop {
                place,
                target,
                drop: None,
                ..
            } => {
                let Known::Part(part) = self.place(*place)? else {
                    return None;
                };
                self.released.push(Released::Part(part));
                Some(*target)
            }
            TerminatorKind::Call {
                func, args, target, ..
            } => {
                self.call(func.ty(self.body, self.tcx), args)?;
                *target
            }
            _ => None,
        }
    }

    fn steps(mut self) -> Option<Vec<Released>> {
        let body = self.body;
        let mut block = START_BLOCK;
        for _ in 0..LIMIT {
            let data = body.basic_blocks.get(block)?;
            for statement in &data.statements {
                self.statement(statement)?;
            }
            let step = &data.terminator.as_ref()?.kind;
            if matches!(step, TerminatorKind::Return) {
                return Some(self.released);
            }
            block = self.follow(step)?;
        }
        None
    }
}

/// The places below one part, as that part sees them.
fn below(held: &Held, step: Step) -> Held {
    held.iter()
        .filter_map(|(path, value)| Some((path.strip_prefix(&[step])?.to_vec(), value.clone())))
        .collect()
}

/// Order the owners that a value holds. The glue must release each of them once and
/// nothing else. So it also shows that nothing releases a kept value here.
pub(super) fn order<'tcx>(tcx: TyCtxt<'tcx>, whole: Ty<'tcx>, held: &Held) -> Option<Vec<Path>> {
    let released = held.iter().filter(|(_, value)| !value.kept());
    let expected: Vec<_> = released.map(|(path, _)| path.clone()).collect();
    if owners::leaf(tcx, whole).is_some() {
        return matches!(&expected[..], [path] if path.is_empty()).then_some(expected);
    }
    let variant = held.keys().find_map(|path| path.first()?.variant());
    let mut found = Vec::new();
    for released in reader(tcx, whole, (variant, None))?.steps()? {
        let Released::Part(step) = released else {
            found.push(Path::new());
            continue;
        };
        let part = owners::along(tcx, whole, &[step])?.pop()?;
        for path in order(tcx, part, &below(held, step))? {
            found.push(join(&[step], &path));
        }
    }
    let mut sorted = found.clone();
    sorted.sort();
    (sorted == expected).then_some(found)
}

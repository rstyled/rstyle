//! A local enum's logical integer tag precedes the cast. Neither runtime
//! storage layout nor the host's pointer width determines that integer.

use super::Unit;
use rustc_abi::{Size, VariantIdx};
use rustc_hir::def_id::DefId;
use rustc_middle::ty::util::{Discr, IntTypeExt};
use rustc_middle::ty::{AdtDef, Ty, TyCtxt};
use serde_json::{Value, json};

impl<'tcx> Unit<'tcx> {
    pub(in super::super) fn cast_tag(&mut self, source: Ty<'tcx>, ctor: DefId) -> Option<Value> {
        let nominal = source.ty_adt_def()?;
        if !nominal.is_enum() || !nominal.did().is_local() {
            return None;
        }
        let (index, variant) = nominal.variants().iter_enumerated().find(|(_, variant)| {
            variant.ctor_def_id() == Some(ctor) && variant.fields.is_empty()
        })?;
        let tag = logical_tag(self.tcx, nominal, index)?;
        let (size, signed) = tag.ty.int_size_and_signed(self.tcx);
        let number = decode(tag.val, size, signed)?;
        Some(json!({
            "constructor": self.definition(ctor),
            "variant": self.definition(variant.def_id),
            "type": self.ty(tag.ty),
            "bits": size.bits(),
            "signed": signed,
            "value": number.decimal()
        }))
    }
}

/// The declaration's legacy field can carry only signed 64-bit values.
pub(super) fn declaration<'tcx>(
    tcx: TyCtxt<'tcx>,
    adt: AdtDef<'tcx>,
    index: VariantIdx,
) -> Option<i64> {
    let tag = logical_tag(tcx, adt, index)?;
    let (size, signed) = tag.ty.int_size_and_signed(tcx);
    decode(tag.val, size, signed)?.narrow()
}

/// Follow the compiler's explicit base and relative offset. Reject an invalid
/// base or overflow instead of serializing a recovery value.
fn logical_tag<'tcx>(
    tcx: TyCtxt<'tcx>,
    adt: AdtDef<'tcx>,
    index: VariantIdx,
) -> Option<Discr<'tcx>> {
    let (explicit, offset) = adt.discriminant_def_for_variant(index);
    let base = match explicit {
        Some(id) => adt.eval_explicit_discr(tcx, id).ok()?,
        None => adt.repr().discr_type().initial_discriminant(tcx),
    };
    let offset = u128::from(offset);
    let (size, _) = base.ty.int_size_and_signed(tcx);
    if offset > size.unsigned_int_max() {
        return None;
    }
    let (tag, overflow) = base.checked_add(tcx, offset);
    (!overflow).then_some(tag)
}

enum Number {
    Signed(i128),
    Unsigned(u128),
}

impl Number {
    fn narrow(&self) -> Option<i64> {
        match self {
            Self::Signed(n) => i64::try_from(*n).ok(),
            Self::Unsigned(n) => i64::try_from(*n).ok(),
        }
    }

    fn decimal(&self) -> String {
        match self {
            Self::Signed(n) => n.to_string(),
            Self::Unsigned(n) => n.to_string(),
        }
    }
}

fn decode(raw: u128, size: Size, signed: bool) -> Option<Number> {
    if size.truncate(raw) != raw {
        return None;
    }
    Some(if signed {
        Number::Signed(size.sign_extend(raw))
    } else {
        Number::Unsigned(raw)
    })
}

#[cfg(test)]
mod tests {
    use super::{Size, decode};
    #[test]
    fn signs_and_widths_belong_to_the_logical_tag() {
        for (raw, width, signed, want) in [
            (0xff, 8, true, "-1"),
            (0x80, 8, true, "-128"),
            (0xff, 8, false, "255"),
            (0x8000_0000, 32, true, "-2147483648"),
            (0x8000_0000, 64, true, "2147483648"),
            (1 << 63, 64, false, "9223372036854775808"),
            (
                1 << 127,
                128,
                true,
                "-170141183460469231731687303715884105728",
            ),
            (
                u128::MAX,
                128,
                false,
                "340282366920938463463374607431768211455",
            ),
        ] {
            let n = decode(raw, Size::from_bits(width), signed).unwrap();
            assert_eq!(n.decimal(), want);
            assert_eq!(n.narrow(), want.parse::<i64>().ok());
        }
        assert!(decode(256, Size::from_bits(8), true).is_none());
    }
}

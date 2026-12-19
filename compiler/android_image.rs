//! A fixed symbol for the trusted Android image loader. App sources never need
//! an unsafe export attribute to expose the one validated entry.

use rustc_hir::{
    ItemKind,
    def::DefKind,
    def_id::{CRATE_DEF_ID, LocalDefId},
};
use rustc_middle::{middle::codegen_fn_attrs::CodegenFnAttrs, ty::TyCtxt, util::Providers};
use rustc_session::Session;
use rustc_span::Symbol;
use std::sync::OnceLock;

const ENTRY: &str = "tonic_app_entry";
pub const TARGET: &str = "aarch64-linux-android";

type AttrProvider = for<'tcx> fn(TyCtxt<'tcx>, LocalDefId) -> CodegenFnAttrs;
static ORIGINAL_ATTRS: OnceLock<AttrProvider> = OnceLock::new();

pub fn queries(_: &Session, providers: &mut Providers) {
    ORIGINAL_ATTRS.get_or_init(|| providers.queries.codegen_fn_attrs);
    providers.queries.codegen_fn_attrs = |tcx, id| {
        let mut attrs = ORIGINAL_ATTRS.get().unwrap()(tcx, id);
        let def_id = id.to_def_id();
        if tcx.def_kind(def_id) == DefKind::Fn
            && tcx.opt_parent(def_id) == Some(CRATE_DEF_ID.to_def_id())
            && tcx
                .opt_item_name(def_id)
                .is_some_and(|name| name.as_str() == ENTRY)
        {
            // Supplying an export name here also makes the entry reachable for
            // object code generation. The source never sets export attributes.
            attrs.symbol_name = Some(Symbol::intern(ENTRY));
        }
        attrs
    };
}

pub fn validate_entry(tcx: TyCtxt<'_>) {
    for id in tcx.hir_root_module().item_ids {
        let item = tcx.hir_item(*id);
        let ItemKind::Fn {
            ident, generics, ..
        } = item.kind
        else {
            continue;
        };
        if ident.name.as_str() != ENTRY {
            continue;
        }
        let def_id = id.owner_id.to_def_id();
        let sig = tcx.fn_sig(def_id).instantiate_identity().skip_binder();
        if generics.params.is_empty()
            && tcx.visibility(def_id).is_public()
            && sig.abi().as_str() == "C"
            && sig.safety().is_safe()
            && !sig.c_variadic()
            && sig.inputs().is_empty()
            && sig.output() == tcx.types.u64
        {
            return;
        }
    }
    tcx.dcx()
        .fatal("Android image requires pub extern \"C\" fn tonic_app_entry() -> u64");
}

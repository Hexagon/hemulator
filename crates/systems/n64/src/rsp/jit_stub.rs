//! Stand-in for the RSP recompiler on hosts Cranelift does not support:
//! every block runs on the block interpreter.

use super::block::Block;
use super::{Rsp, RspHost};

pub(super) type JitFn = fn();

#[derive(Default)]
pub(super) struct JitCtx;

pub(super) struct Jit;

impl Jit {
    pub(super) fn new() -> Option<Self> {
        None
    }

    pub(super) fn collect(&mut self) -> bool {
        false
    }

    pub(super) fn get(&mut self, _: &Block) -> Option<Option<JitFn>> {
        Some(None)
    }
}

pub(super) fn supported(_: &Block) -> bool {
    false
}

impl Rsp {
    pub(super) fn exec_native(
        &mut self,
        _: &Block,
        _: JitFn,
        _: usize,
        _: &mut dyn RspHost,
    ) -> Option<usize> {
        unreachable!("no recompiler on this host")
    }
}

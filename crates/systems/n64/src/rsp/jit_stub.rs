//! Stand-in for the RSP recompiler on hosts Cranelift does not support: the
//! block engine runs everything.

use super::block::{Block, Place, Rest};
use super::{Rsp, RspHost};
use std::sync::Arc;

pub(super) struct Native;

impl Native {
    pub(super) fn new(_: bool) -> Self {
        Self
    }

    pub(super) fn is_on(&self) -> bool {
        false
    }

    pub(super) fn imem_changed(&mut self, _: u32, _: u32) {}

    #[cfg(test)]
    pub(super) fn compiled(&self) -> usize {
        0
    }
}

impl Rsp {
    pub(super) fn run_native(&mut self, place: Place, _: &mut dyn RspHost) -> Rest {
        Rest::NoCode(place)
    }

    pub(super) fn request_native(&mut self, _: Place, _: &Arc<Block>) {}
}

//! Hosts without a module of their own: nothing can be made.

use crate::{Devices, Message, Stop, LINES};
use std::convert::Infallible;

pub fn available() -> Result<(), String> {
    Err("This machine needs a 64-bit PC (x86-64) with Windows or Linux.".into())
}

/// The memory of this computer in bytes, if that is known
pub fn installed_memory() -> Option<u64> {
    None
}

#[derive(Clone)]
pub struct Machine(Infallible);
#[derive(Clone)]
pub struct Memory(Infallible);
pub struct Processor(Infallible);
#[derive(Clone)]
pub struct Stopper(Infallible);

impl Machine {
    pub fn new(_processors: u32, _memory: &[(u64, u64)]) -> Result<(Self, Vec<Processor>), String> {
        Err(available().err().unwrap_or_default())
    }

    pub fn memory(&self) -> &Memory {
        match self.0 {}
    }

    pub fn interrupt(&self, _message: Message) -> Result<(), String> {
        match self.0 {}
    }

    pub fn set_lines(&self, _messages: &[Option<Message>; LINES]) -> Result<(), String> {
        match self.0 {}
    }
}

impl Memory {
    pub fn read(&self, _address: u64, _data: &mut [u8]) -> bool {
        match self.0 {}
    }

    pub fn write(&self, _address: u64, _data: &[u8]) -> bool {
        match self.0 {}
    }
}

impl Processor {
    pub fn stopper(&self) -> Stopper {
        match self.0 {}
    }

    pub fn start_at(&mut self, _page: u8) -> Result<(), String> {
        match self.0 {}
    }

    pub fn run(&mut self, _devices: &dyn Devices) -> Result<Stop, String> {
        match self.0 {}
    }
}

impl Stopper {
    pub fn stop(&self) {
        match self.0 {}
    }
}

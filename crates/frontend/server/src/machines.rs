//! What the clients ask for: the list of packages, and the machine that runs

use crate::catalog::{self, Catalog, Entry};
use crate::machine::Machine;
use emu_frontend::settings::Settings;
use emu_stream::{App, Choice, Controls, Host, Stream};
use std::fs;
use std::sync::{Mutex, MutexGuard, PoisonError};

pub struct Machines {
    catalog: Catalog,
    settings: Settings,
    /// One at a time, since there is one client
    running: Mutex<Option<Machine>>,
}

impl Machines {
    pub fn new(catalog: Catalog, settings: Settings) -> Self {
        Self {
            catalog,
            settings,
            running: Mutex::default(),
        }
    }

    fn running(&self) -> MutexGuard<'_, Option<Machine>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open(&self, entry: &Entry) -> Result<Machine, String> {
        let project = self.catalog.machine(entry)?;
        let picture = self.catalog.last_picture(entry);
        Machine::open(entry.app.id, &project, picture, &self.settings)
    }
}

impl Host for Machines {
    fn apps(&self) -> Vec<App> {
        let running = self.running();
        let with_cover = |mut entry: Entry| {
            let own = self.catalog.own_cover(&entry);
            entry.app.cover = own.and_then(|file| catalog::version(&file));
            if entry.app.cover.is_none() {
                let machine = running
                    .as_ref()
                    .filter(|machine| machine.app == entry.app.id);
                let time = machine.and_then(Machine::picture_time);
                entry.app.cover = time
                    .map(catalog::time_version)
                    .or_else(|| catalog::version(&self.catalog.last_picture(&entry)));
            }
            let system = self.catalog.system(&entry);
            entry.app.group = system.map(|system| system.name().into());
            entry.app
        };
        self.catalog.entries().into_iter().map(with_cover).collect()
    }

    fn cover(&self, app: u32) -> Option<Vec<u8>> {
        let mut entries = self.catalog.entries().into_iter();
        let entry = entries.find(|entry| entry.app.id == app)?;
        if let Some(file) = self.catalog.own_cover(&entry) {
            return fs::read(file).ok();
        }
        let now = {
            let running = self.running();
            let machine = running.as_ref().filter(|machine| machine.app == app);
            machine.and_then(Machine::picture)
        };
        now.or_else(|| fs::read(self.catalog.last_picture(&entry)).ok())
    }

    fn running(&self) -> Option<u32> {
        let running = self.running();
        let machine = running.as_ref().filter(|machine| !machine.has_ended());
        machine.map(|machine| machine.app)
    }

    fn launch(&self, app: u32) -> Result<(), String> {
        let mut entries = self.catalog.entries().into_iter();
        let entry = entries.find(|entry| entry.app.id == app);
        let entry = entry.ok_or("The package is gone")?;
        let mut running = self.running();
        if let Some(machine) = running.take() {
            machine.close();
        }
        log::info!("Starting {}", entry.app.title);
        let machine = self.open(&entry).map_err(|error| {
            log::error!("{}: {error}", entry.app.title);
            format!("{} did not start: {error}", entry.app.title)
        })?;
        *running = Some(machine);
        Ok(())
    }

    fn connect(&self, stream: Stream) {
        if let Some(machine) = &mut *self.running() {
            machine.play(stream);
        }
    }

    fn quit(&self) {
        if let Some(machine) = self.running().take() {
            machine.close();
        }
    }

    fn controls(&self) -> Controls {
        let running = self.running();
        running.as_ref().map(Machine::controls).unwrap_or_default()
    }

    fn menu(&self) -> Vec<Choice> {
        self.running().as_ref().map_or(Vec::new(), Machine::menu)
    }

    fn choose(&self, id: &str) -> Result<String, String> {
        let running = self.running();
        running.as_ref().ok_or("No machine runs")?.choose(id)
    }
}

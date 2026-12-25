//! What the runners of the SingleStepTests suites have in common.
//!
//! A suite is a directory with one file for each opcode, `.json` or `.json.gz`,
//! each an array of cases with the state before and after an instruction.
//! See <https://github.com/SingleStepTests>.

use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// How many cases of each file to run, unless `SST_CASES` gives another number.
/// The first ones find any error in practice.
const CASES_PER_FILE: usize = 1000;

pub fn number(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("{value} is not a number"))
}

/// The memory cells `[address, value]` of a state
pub fn cells(state: &Value) -> impl Iterator<Item = (usize, u8)> + '_ {
    let ram = state["ram"].as_array().expect("ram");
    ram.iter()
        .map(|cell| (number(&cell[0]) as usize, number(&cell[1]) as u8))
}

/// The name of an opcode: the file name without its extensions, in upper case
fn opcode_name(path: &Path) -> String {
    let name = path.file_name().unwrap().to_string_lossy().to_uppercase();
    name.trim_end_matches(".GZ")
        .trim_end_matches(".JSON")
        .to_string()
}

fn load(path: &Path) -> Vec<Value> {
    let mut bytes = std::fs::read(path).expect("test file");
    if path.extension().is_some_and(|e| e == "gz") {
        let mut unpacked = Vec::new();
        flate2::read::MultiGzDecoder::new(bytes.as_slice())
            .read_to_end(&mut unpacked)
            .expect("gzip file");
        bytes = unpacked;
    }
    serde_json::from_slice(&bytes).expect("test file format")
}

/// Run the suite in the directory that the environment variable `variable`
/// names, on all processor cores.
///
/// `check` gets the name of the opcode and a case, and returns what differs, or
/// an empty string. `None` leaves the case out. Fails if any case differs.
pub fn run_suite<F>(variable: &str, check: F)
where
    F: Fn(&str, &Value) -> Option<String> + Sync,
{
    let dir = std::env::var(variable).unwrap_or_else(|_| panic!("{variable} is not set"));
    let limit = std::env::var("SST_CASES").map_or(CASES_PER_FILE, |text| {
        text.parse().expect("SST_CASES is not a number")
    });
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("{dir}: {error}"))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| {
            let name = path.to_string_lossy();
            (name.ends_with(".json") || name.ends_with(".json.gz")) && !name.contains("metadata")
        })
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no test files in {dir}");

    let next = AtomicUsize::new(0);
    let count = AtomicUsize::new(0);
    // Opcode: number of failures and the first of them
    let failures = Mutex::new(BTreeMap::<String, (usize, String)>::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let opcode = opcode_name(path);
                    for case in load(path).iter().take(limit) {
                        let Some(wrong) = check(&opcode, case) else {
                            continue;
                        };
                        count.fetch_add(1, Ordering::Relaxed);
                        if !wrong.is_empty() {
                            let mut failures = failures.lock().unwrap();
                            let entry = failures
                                .entry(opcode.clone())
                                .or_insert_with(|| (0, format!("{}: {wrong}", case["name"])));
                            entry.0 += 1;
                        }
                    }
                }
            });
        }
    });

    let failures = failures.into_inner().unwrap();
    let failed: usize = failures.values().map(|(count, _)| count).sum();
    for (opcode, (count, first)) in &failures {
        println!("{opcode}: {count} failed, first {first}");
    }
    let count = count.into_inner();
    println!("{} files, {failed} of {count} cases failed", files.len());
    assert!(count > 0, "no cases were run");
    assert!(failures.is_empty(), "{} opcodes failed", failures.len());
}

/// Compares registers with the expected state and collects what differs
pub struct Differences<'a> {
    expected: &'a Value,
    text: String,
}

impl<'a> Differences<'a> {
    pub fn new(expected: &'a Value) -> Self {
        Self {
            expected,
            text: String::new(),
        }
    }

    pub fn value(&mut self, name: &str, got: u64, want: u64) {
        if got != want {
            self.text += &format!("{name}={got:X} instead of {want:X}, ");
        }
    }

    #[allow(dead_code)] // Not every runner needs it
    pub fn register(&mut self, name: &str, got: impl Into<u64>) {
        self.value(name, got.into(), number(&self.expected[name]));
    }

    #[allow(dead_code)] // Not every runner needs it
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn finish(self) -> String {
        self.text.trim_end_matches(", ").to_string()
    }
}

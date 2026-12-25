//! Checks that every system has the smoke tests that `AGENTS.md` asks for.

use std::fs;
use std::path::Path;

const SMOKE_TESTS: [&str; 3] = ["smoke_graphics", "smoke_sound", "smoke_controls"];

/// Tests that a system does not have yet, and why. Remove the line with the reason.
const MISSING: [(&str, &[&str], &str); 2] = [
    ("nds", &["smoke_sound"], "the sound is not emulated yet"),
    (
        "ps1",
        &SMOKE_TESTS,
        "test_ps1_smoke_test_exe checks the picture; nothing checks sound and controls",
    ),
];

/// All Rust code below `folder`
fn code(folder: &Path) -> String {
    let mut code = String::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            code += &self::code(&path);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            code += &fs::read_to_string(&path).unwrap();
        }
    }
    code
}

#[test]
fn every_system_has_smoke_tests() {
    let systems = Path::new(env!("CARGO_MANIFEST_DIR")).join("../systems");
    let mut problems = Vec::new();
    let mut count = 0;
    for entry in fs::read_dir(systems).unwrap() {
        let folder = entry.unwrap().path();
        // Not what Git leaves behind of a system from another branch
        if !folder.join("Cargo.toml").exists() {
            continue;
        }
        count += 1;
        let name = folder.file_name().unwrap().to_str().unwrap();
        let code = code(&folder.join("src"));
        // Attributes with a reason to skip the test do not count
        let code: String = code.split_whitespace().collect::<Vec<_>>().join(" ");
        let known = MISSING.iter().find(|(system, ..)| *system == name);
        for test in SMOKE_TESTS {
            let is_there = code.contains(&format!("#[test] fn {test}()"));
            let is_known = known.is_some_and(|(_, tests, _)| tests.contains(&test));
            match (is_there, is_known) {
                (false, false) => problems.push(format!("{name} has no {test}")),
                (true, true) => problems.push(format!("{name} has {test}: remove it from MISSING")),
                _ => {}
            }
        }
    }
    assert!(count > 20, "only {count} systems found");
    assert!(problems.is_empty(), "see AGENTS.md: {problems:#?}");
}

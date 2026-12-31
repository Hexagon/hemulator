"""Run with: python3 -m unittest discover -s .github/scripts"""
import unittest

import check as c


def plan(*modules, own=False, files=None):
    return c.make_plan(list(modules), own, files)


class WhatAChangeAffects(unittest.TestCase):
    def test_a_system_is_tested_alone(self):
        self.assertEqual(plan(files=["crates/systems/nes/src/ppu.rs"]).crates, {"nes": None})

    def test_a_chip_is_tested_with_its_users(self):
        crates = plan(files=["crates/core/src/gte.rs"]).crates
        self.assertEqual(crates, {"core": {"gte", "cpu_mips_r3000a"}, "ps1": None})

    def test_a_chip_in_a_group_is_found_by_its_names(self):
        crates = plan("core/apu/pokey").crates
        self.assertIn("apu/pokey", crates["core"])
        self.assertIn("atari800", crates)
        self.assertNotIn("nes", crates)

    def test_users_of_users_count(self):
        """The network card is built from a chip that no system names."""
        crates = plan("core/dp8390").crates
        self.assertIn("ne2000", crates["core"])
        self.assertIn("pc", crates)

    def test_a_folder_is_one_module(self):
        self.assertEqual(plan(own=True, files=["crates/core/src/cpu_vr4300/jit.rs"]).crates, {"core": {"cpu_vr4300"}})

    def test_own_leaves_out_the_users(self):
        self.assertEqual(plan("core/cpu_6502", own=True).crates, {"core": {"cpu_6502"}})
        self.assertEqual(plan("pc/disk_image", own=True).crates, {"pc": {"disk_image"}})

    def test_what_all_share_means_everything(self):
        for file in ("Cargo.lock", "crates/core/src/lib.rs", "crates/core/Cargo.toml"):
            self.assertTrue(plan(files=[file]).whole, file)

    def test_a_test_rom_belongs_to_its_system(self):
        self.assertIn("msx", plan(files=["test_roms/msx/test.rom"]).crates)

    def test_text_needs_no_tests(self):
        crates = plan(files=["README.md", "docs/src/index.md", "crates/systems/nes/README.md"])
        self.assertEqual(c.commands(crates, c.folders()), [["cargo", "fmt", "--all", "--", "--check"]])

    def test_an_unknown_module_is_an_error(self):
        for name in ("nintendo", "core/cpu_6503"):
            with self.assertRaises(SystemExit):
                plan(name)

    def test_the_recompilers_are_built(self):
        commands = c.commands(plan("core/cpu_vr4300"), c.folders())
        self.assertTrue(all(c.CORE_FEATURES in command for command in commands[1:]))


if __name__ == "__main__":
    unittest.main()

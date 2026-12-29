"""Run with: python3 -m unittest discover -s .github/scripts"""
import copy
import unittest

import game_reports as g
import os_reports as o


def issue(name="Example OS 2", machine="IBM AT (80286)", way="Installed on the hard disk", result=g.WORKS,
          version="0.0.47", problems="_No response_"):
    return {"body": f"### Operating system\n\n{name}\n\n### Motherboard\n\n{machine}\n\n"
                    f"### How do you run it?\n\n{way}\n\n### Does it work?\n\n{result}\n\n"
                    f"### Hemulator version\n\n{version}\n\n### Problems\n\n{problems}\n\n"
                    "### Hardware and other comments\n\n### Motherboard\n\nIBM XT (8088)\n"}


SYSTEMS = [{"name": "Example OS 2", "needs": "a 286", "unfit": ["IBM XT (8088)"], "types": {
    "Generic (no limits)": {"status": "partly", "version": "0.0.46", "note": "No sound", "reports": []}}}]


class OperatingSystems(unittest.TestCase):
    def setUp(self):
        self.systems = copy.deepcopy(SYSTEMS)

    def test_the_list_is_in_order(self):
        o.check()

    def test_good(self):
        report = o.read_report(issue())
        self.assertTrue(report["good"])
        self.assertEqual(report["type"], "IBM AT (80286)")

    def test_problems_are_not_good(self):
        for answers in ({"problems": "No sound"}, {"result": g.RESULTS[1]}, {"result": g.RESULTS[2]}):
            self.assertFalse(o.read_report(issue(**answers))["good"], msg=answers)

    def test_unusable(self):
        for answers in ({"name": "<b>"}, {"name": "x | y"}, {"machine": "Pentium 4"},
                        {"way": "Other"}, {"result": "Yes"}, {"version": "new"}):
            with self.assertRaises(g.Invalid, msg=answers):
                o.read_report(issue(**answers))

    def test_add_to_a_known_system(self):
        o.add(self.systems, 5, o.read_report(issue(name="example os 2")))
        self.assertEqual(list(self.systems[0]["types"]), ["IBM AT (80286)", "Generic (no limits)"])
        self.assertEqual(o.matrix(self.systems).splitlines()[-1],
                         "| **Example OS 2** | – | ✅ | ? | ? | ? | ? | ? | ? | ? | 🟡 |")
        with self.assertRaises(g.Invalid):
            o.add(self.systems, 5, o.read_report(issue()))

    def test_a_working_report_replaces_an_earlier_problem(self):
        o.add(self.systems, 5, o.read_report(issue(machine="Generic (no limits)")))
        self.assertEqual(self.systems[0]["types"]["Generic (no limits)"], {
            "status": "works", "version": "0.0.47", "note": "Installed on the hard disk",
            "reports": [5]})

    def test_a_commit_does_not_replace_a_release(self):
        o.add(self.systems, 5, o.read_report(issue()))
        o.add(self.systems, 6, o.read_report(issue(version="abcdef1")))
        known = self.systems[0]["types"]["IBM AT (80286)"]
        self.assertEqual((known["version"], known["reports"]), ("0.0.47", [5, 6]))

    def test_add_a_new_system(self):
        o.add(self.systems, 5, o.read_report(issue(name="Other OS", machine="IBM XT (8088)")))
        self.assertEqual(self.systems[1]["name"], "Other OS")
        self.assertIn("| Other OS | ✅ Works | 0.0.47 | Installed on the hard disk ([#5]",
                      o.page(self.systems))

    def test_a_type_that_is_too_old(self):
        with self.assertRaises(g.Invalid):
            o.add(self.systems, 5, o.read_report(issue(machine="IBM XT (8088)")))


if __name__ == "__main__":
    unittest.main()

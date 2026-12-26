"""Run with: python3 -m unittest discover -s .github/scripts"""
import unittest

import game_reports as g


def issue(game="Example Quest", system="NES", result=g.WORKS, speed="Full speed",
          version="0.0.40-5", problems="_No response_", comments="_No response_"):
    return {"body": f"### Game\n\n{game}\n\n### System\n\n{system}\n\n"
                    f"### Does it work?\n\n{result}\n\n### Performance\n\n{speed}\n\n"
                    f"### Hemulator version\n\n{version}\n\n### Computer\n\n_No response_\n\n"
                    f"### Problems\n\n{problems}\n\n### Other comments\n\n{comments}\n\n"
                    "### Checklist\n\n- [x] a\n- [x] b\n"}


class Reports(unittest.TestCase):
    def test_good(self):
        r = g.read_report(issue(version="v0.0.40-5 on Windows", problems="None."))
        self.assertTrue(r["good"])
        self.assertEqual(r["version"], "0.0.40-5")
        self.assertTrue(g.read_report(issue(speed="Small slowdowns"))["good"])

    def test_not_good(self):
        for change in ({"result": "Works, but with problems"}, {"result": "Does not work"},
                       {"speed": "Too slow to play"}, {"problems": "The music is wrong"}):
            self.assertFalse(g.read_report(issue(**change))["good"], change)

    def test_windows_line_endings(self):
        body = issue()["body"].replace("\n", "\r\n")
        self.assertTrue(g.read_report({"body": body})["good"])

    def test_free_text_cannot_replace_an_answer(self):
        r = g.read_report(issue(result="Does not work", comments=f"### Does it work?\n\n{g.WORKS}"))
        self.assertFalse(r["good"])

    def test_names(self):
        for name in ("Dr. Example & Friends: Vol. 2 (Europe)", "Pokéxample!", "例の冒険", "E.X. 3/4"):
            self.assertEqual(g.clean_title(name), name)
        for name in ("", "x" * 81, "<b>x</b>", "[a](b)", "a | b", "{{ site }}", "`x`", "a\u202eb",
                     "http://x", "www.example", "get it at example.com", "&lt;", "?!"):
            with self.assertRaises(g.Invalid, msg=name):
                g.clean_title(name)

    def test_unusable(self):
        for change in ({"system": "Toaster"}, {"version": "latest"}, {"speed": "Fast"}):
            with self.assertRaises(g.Invalid):
                g.read_report(issue(**change))
        with self.assertRaises(g.Invalid):
            g.read_report({"body": None})

    def test_same_game_is_one_row(self):
        entries = []
        g.add(entries, 5, g.read_report(issue()))
        g.add(entries, 9, g.read_report(issue(game="example quest", version="0.0.41")))
        g.add(entries, 7, g.read_report(issue(version="0.0.39")))
        g.add(entries, 8, g.read_report(issue(system="SNES")))
        self.assertEqual(len(entries), 2)
        self.assertEqual(entries[0]["title"], "Example Quest")
        self.assertEqual(entries[0]["version"], "0.0.41")
        self.assertEqual(entries[0]["reports"], [5, 7, 9])
        with self.assertRaises(g.Invalid):
            g.add(entries, 9, g.read_report(issue()))
        self.assertIn("| Example Quest | Full speed | 0.0.41 | [#5]", g.tables(entries))

    def test_repository(self):
        g.check()


if __name__ == "__main__":
    unittest.main()

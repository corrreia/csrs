"""tools/upstream_watch.py without the network: what one run writes into the
issue the next run reads back, and what counts as a change."""
import unittest
import upstream_watch as w

DEFAULTS = {"metamod": "2.0.0-git1483", "multiaddonmanager": "1.7.2"}


def src(id, text=None):
    return {"id": id, "text": text or id, "link": "https://example.com/" + id}


class UpstreamWatch(unittest.TestCase):
    def test_state_survives_the_issue_body(self):
        # A commit message may hold "-->", which would end the hidden comment.
        state = {"s2sdk": src("abc", "abc Fix x --> y | z"), "cs2": src("1.41.9.2")}
        body = w.render_body(state, {}, DEFAULTS, "now")
        self.assertEqual(w.parse_state(body), state)

    def test_changes(self):
        old = {"cs2": src("1.41.9.2"), "metamod": src("2.0.0-git1483"), "s2sdk": src("a")}
        new = {
            "cs2": src("1.41.9.3"),       # moved
            "metamod": src("2.0.0-git1483"),
            "s2sdk": None,                # couldn't check this run: not a change
            "inventory-simulator": src("b"),  # new source: the baseline, not a change
        }
        self.assertEqual(w.changes(old, new), ["cs2"])

    def test_behind_our_defaults(self):
        # Releases are tagged "v1.7.2", our default is "1.7.2".
        self.assertEqual(w.behind({"metamod": src("2.0.0-git1483"), "multiaddonmanager": src("v1.7.2")}, DEFAULTS), [])
        late = w.behind({"metamod": src("2.0.0-git1490"), "multiaddonmanager": src("v1.8")}, DEFAULTS)
        self.assertEqual(len(late), 2)

    def test_our_defaults_are_the_pinned_versions(self):
        # The same file the supervisor's defaults come from (crates/csrs-server/pinned.toml).
        d = w.our_defaults()
        self.assertEqual(set(d), {"metamod", "multiaddonmanager"})
        self.assertTrue(all(isinstance(v, str) and v for v in d.values()), d)

    def test_only_our_issues_are_read_back(self):
        bot = {"user": {"login": "github-actions[bot]"}, "author_association": "NONE"}
        owner = {"user": {"login": "someone"}, "author_association": "OWNER"}
        stranger = {"user": {"login": "someone-else"}, "author_association": "NONE"}
        self.assertEqual([w.ours(i) for i in (bot, owner, stranger)], [True, True, False])


if __name__ == "__main__":
    unittest.main()

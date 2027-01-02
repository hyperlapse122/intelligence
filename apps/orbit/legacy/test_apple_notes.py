import json
import shutil
import subprocess
import unittest
from pathlib import Path
from unittest.mock import patch

import apple_notes


class AppleNotesTests(unittest.TestCase):
    def test_account_binding(self):
        self.assertEqual(
            apple_notes.identity({"accounts": ["a", "b"]}),
            apple_notes.identity({"accounts": ["b", "a"]}),
        )
        self.assertNotEqual(
            apple_notes.identity({}), apple_notes.identity({"accounts": ["a"]})
        )
        for accounts in ([], None, "a", ["a", "a"], [" "], [1]):
            with self.subTest(accounts=accounts), self.assertRaises(ValueError):
                apple_notes.identity({"accounts": accounts})

    @patch("apple_notes.subprocess.run")
    def test_rejects_failed_or_partial_read(self, run):
        item = {"id": "id", "title": "Title", "text": "Body"}
        for output in (
            b"{",
            b'{"items":[]}',
            b'{"complete":true,"items":[{}]}',
            json.dumps({"complete": True, "items": [item, item]}).encode(),
            json.dumps({"complete": True, "items": [dict(item, text=None)]}).encode(),
        ):
            run.return_value.stdout = output
            with self.subTest(output=output), self.assertRaises(ValueError):
                apple_notes.fetch({}, None)
        for error in (
            FileNotFoundError(),
            subprocess.CalledProcessError(1, []),
            subprocess.TimeoutExpired([], 600),
        ):
            run.side_effect = error
            with self.subTest(error=error), self.assertRaises(ValueError):
                apple_notes.fetch({}, None)

    @patch("apple_notes.subprocess.run")
    def test_complete_body_at_utf8_limit(self, run):
        body = "é" * (2 * 1024 * 1024)
        item = {"id": "n", "title": "Title", "text": body}
        snapshot = {"complete": True, "items": [item]}
        run.return_value.stdout = json.dumps(snapshot, ensure_ascii=False).encode()
        self.assertEqual(apple_notes.fetch({}, None)[0]["text"], body)
        item["text"] += "x"
        run.return_value.stdout = json.dumps(snapshot, ensure_ascii=False).encode()
        with self.assertRaises(ValueError):
            apple_notes.fetch({}, None)

    @unittest.skipUnless(shutil.which("node"), "Node required for JXA fixtures")
    def test_script_with_synthetic_notes(self):
        # Run the shipped script with synthetic Apple Events, even on macOS.
        runner = subprocess.run
        fixture = """
        let reads = 0;
        function forbidden() { throw Error("protected or unselected data read"); }
        function Application() {
            return {accounts() {
                reads++;
                const changed = reads === 2;
                const locked = {id: () => "s", passwordProtected: () => true,
                    name: forbidden, plaintext: forbidden, modificationDate: forbidden};
                const note = {id: () => "n", passwordProtected: () => false,
                    name: () => "Café", plaintext: () => "Body",
                    modificationDate: () => new Date(changed && mode === "edit" ? 1 : 0)};
                return [{id: () => "cloud", notes: () =>
                    mode === "empty" || changed && mode === "delete" ? [locked] : [locked, note]},
                    {id: () => "local", notes: () => {
                        if (mode === "selected") forbidden();
                        return [{...note, id: () => "l"}];
                    }}];
            }};
        }
        """

        def execute(cmd, **kwargs):
            source = Path(cmd[-2]).read_text()
            code = fixture + source + f"\nconst mode = {json.dumps(mode)};"
            code += f"console.log(run([{json.dumps(cmd[-1])}]));"
            return runner(["node", "-e", code], **kwargs)

        with patch("apple_notes.subprocess.run", side_effect=execute):
            mode = "all"
            rows = apple_notes.fetch({}, None)
            self.assertEqual({r["id"] for r in rows}, {"n", "l"})
            mode = "selected"
            selection = {"accounts": ["cloud"]}
            self.assertEqual(
                apple_notes.fetch(selection, None),
                [
                    {
                        "id": "n",
                        "title": "Café",
                        "text": "Body",
                        "citation": "apple_notes:n",
                    }
                ],
            )
            mode = "empty"
            self.assertEqual(apple_notes.fetch(selection, None), [])
            with self.assertRaises(ValueError):
                apple_notes.fetch({"accounts": ["gone"]}, None)
            for mode in ("edit", "delete"):
                with self.subTest(mode=mode), self.assertRaises(ValueError):
                    apple_notes.fetch(selection, None)

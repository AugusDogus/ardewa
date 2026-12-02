import importlib.machinery
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


def load_tool():
    loader = importlib.machinery.SourceFileLoader("ardewa_ai", os.path.join(HERE, "ardewa-ai"))
    spec = importlib.util.spec_from_loader("ardewa_ai", loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


ai = load_tool()


def fixture_windows():
    with open(os.path.join(HERE, "fixtures", "ardia-windows.json"), encoding="utf-8") as fh:
        return json.load(fh)


def model_tabs(n):
    return [{"ref": i, "id": f"tab-{i}", "title": f"Tab {i}", "host": "example.com"} for i in range(1, n + 1)]


def completed(stdout="", stderr="", code=0):
    return subprocess.CompletedProcess([], code, stdout, stderr)


class FakeModel:
    def __init__(self, answer):
        self.answer = answer
        self.calls = []

    def ask(self, system, prompt, schema, name):
        self.calls.append((system, prompt, schema, name))
        return ai.extract_json(self.answer) if isinstance(self.answer, str) else self.answer


class FakeArdia:
    def __init__(self, windows, apply_results):
        self._windows = windows
        self.apply_results = list(apply_results)
        self.applied = []

    def windows(self):
        return self._windows

    def apply(self, ops):
        self.applied.append(ops)
        return self.apply_results.pop(0)


class PlanValidation(unittest.TestCase):
    def test_keeps_a_clean_plan(self):
        raw = {"folders": [
            {"name": "Work", "icon": "\U0001F4BC", "color": "blue", "tabs": [3, 1]},
            {"name": "Trip", "icon": "\u2708\ufe0f", "color": "cyan", "tabs": [2, 4]},
        ]}
        plan = ai.validate_plan(raw, model_tabs(5))
        self.assertEqual(plan, [
            {"name": "Work", "tabs": ["tab-1", "tab-3"], "icon": "\U0001F4BC", "color": "blue"},
            {"name": "Trip", "tabs": ["tab-2", "tab-4"], "icon": "\u2708\ufe0f", "color": "cyan"},
        ])

    def test_drops_unknown_ids_and_duplicates(self):
        raw = {"folders": [
            {"name": "A", "tabs": [1, 1, 99, -1, 0, True, "tab-2", "constructor", "__proto__", None, [1]]},
            {"name": "B", "tabs": [2, 3, "#4", "4", 5.0]},
        ]}
        plan = ai.validate_plan(raw, model_tabs(5))
        self.assertEqual(plan[0]["tabs"], ["tab-1", "tab-2"])
        self.assertEqual(plan[1]["tabs"], ["tab-3", "tab-4", "tab-5"])

    def test_folder_with_fewer_than_two_tabs_stays_loose(self):
        raw = {"folders": [{"name": "Lonely", "tabs": [1]}, {"name": "Pair", "tabs": [2, 3]}, {"name": "Ghosts", "tabs": [77, 88]}]}
        plan = ai.validate_plan(raw, model_tabs(3))
        self.assertEqual([f["name"] for f in plan], ["Pair"])

    def test_huge_names_and_control_characters(self):
        raw = {"folders": [
            {"name": "Research " * 40, "tabs": [1, 2]},
            {"name": "Ev\u202eil\x00Na\u200bme\r\n", "tabs": [3, 4]},
            {"name": "\u0007\u202a   ", "tabs": [5, 6]},
            {"name": 42, "tabs": [7, 8]},
        ]}
        plan = ai.validate_plan(raw, model_tabs(8))
        self.assertEqual(len(plan), 2)
        self.assertLessEqual(len(plan[0]["name"]), ai.MAX_FOLDER_NAME)
        self.assertTrue(plan[0]["name"].startswith("Research"))
        self.assertEqual(plan[1]["name"], "Evil Name")
        for folder in plan:
            self.assertNotRegex(folder["name"], "[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u202a-\u202e\u2066-\u2069]")

    def test_bad_colours_are_omitted_and_aliases_map(self):
        raw = {"folders": [
            {"name": "A", "color": "chartreuse", "tabs": [1, 2]},
            {"name": "B", "color": "GRAY", "tabs": [3, 4]},
            {"name": "C", "color": ["red"], "tabs": [5, 6]},
            {"name": "D", "color": " Orange ", "tabs": [7, 8]},
        ]}
        plan = ai.validate_plan(raw, model_tabs(8))
        self.assertNotIn("color", plan[0])
        self.assertEqual(plan[1]["color"], "grey")
        self.assertNotIn("color", plan[2])
        self.assertEqual(plan[3]["color"], "orange")

    def test_non_emoji_icons_are_omitted(self):
        icons = ["W", "\U0001F4BC\U0001F4BC", "symbol:star", "<img>", "", 7, "\U0001F4BCx", "\u200d", "\U0001F1FA"]
        raw = {"folders": [{"name": f"F{i}", "icon": icon, "tabs": [2 * i + 1, 2 * i + 2]} for i, icon in enumerate(icons)]}
        plan = ai.validate_plan(raw, model_tabs(2 * len(icons)))
        self.assertTrue(all("icon" not in f for f in plan))

    def test_real_emoji_shapes_pass(self):
        for icon in ["\U0001F3B5", "\u2708\ufe0f", "\U0001F468\u200d\U0001F4BB", "\U0001F44D\U0001F3FD", "\U0001F1EF\U0001F1F5", "1\ufe0f\u20e3", "\u2764\ufe0f"]:
            self.assertTrue(ai.is_single_emoji(icon), repr(icon))

    def test_at_most_six_folders_and_names_merge(self):
        raw = {"folders": [{"name": f"F{i}", "tabs": [2 * i + 1, 2 * i + 2]} for i in range(8)]}
        raw["folders"].append({"name": "f0", "tabs": [17, 18]})
        plan = ai.validate_plan(raw, model_tabs(18))
        self.assertEqual(len(plan), ai.MAX_FOLDERS)
        self.assertEqual(plan[0]["tabs"], ["tab-1", "tab-2", "tab-17", "tab-18"])

    def test_rejects_answers_without_folders(self):
        for raw in ({"folders": "nope"}, {"other": []}, "text", 3):
            with self.assertRaises(ai.AiError):
                ai.validate_plan(raw, model_tabs(3))
        self.assertEqual(ai.validate_plan([{"name": "A", "tabs": [1, 2]}], model_tabs(2))[0]["name"], "A")

    def test_ops_and_summary(self):
        plan = [{"name": "Work", "tabs": ["a", "b"], "icon": "\U0001F4BC", "color": "blue"}, {"name": "Trip", "tabs": ["c", "d", "e"]}]
        ops = ai.group_ops(plan, "main")
        self.assertEqual(ops[0], {"op": "group.create", "tabs": ["a", "b"], "pinned": False, "name": "Work", "icon": "\U0001F4BC", "color": "blue", "window": "main"})
        self.assertNotIn("icon", ai.group_ops(plan, "main", with_icons=False)[0])
        self.assertEqual(ai.tidy_summary(plan), "Tidied 5 tabs into 2 folders: Work, Trip")


class LooseTabs(unittest.TestCase):
    def test_selects_unpinned_ungrouped_web_tabs_of_the_focused_window(self):
        window = ai.pick_window(fixture_windows())
        self.assertEqual(window["id"], "main")
        ids = [t["id"] for t in ai.loose_tabs(window)]
        self.assertEqual(ids, ["tab-mx5uz2w07j0n-7", "tab-mx5uz2w07j0n-j"])

    def test_prompt_carries_titles_and_hostnames_only(self):
        tabs = ai.tabs_for_model(ai.loose_tabs(ai.pick_window(fixture_windows())))
        prompt = ai.tidy_prompt(tabs)
        self.assertIn("news.ycombinator.com", prompt)
        self.assertIn("discogs.com", prompt)
        self.assertNotIn("secret", prompt)
        self.assertNotIn("https://", prompt)
        self.assertNotIn("tab-mx5", prompt)

    def test_window_choice(self):
        windows = [
            {"id": "little", "kind": "little", "focused": True, "tabs": []},
            {"id": "w1", "kind": "normal", "focused": False, "tabs": []},
            {"id": "w2", "kind": "normal", "focused": True, "tabs": []},
        ]
        self.assertEqual(ai.pick_window(windows)["id"], "w2")
        windows[2]["focused"] = False
        self.assertEqual(ai.pick_window(windows)["id"], "w1")
        self.assertEqual(ai.pick_window(windows, "w2")["id"], "w2")
        with self.assertRaises(ai.AiError):
            ai.pick_window(windows, "little")
        with self.assertRaises(ai.AiError):
            ai.pick_window([])

    def test_other_profile_tabs_stay_out(self):
        window = {"id": "w", "kind": "normal", "profile": "p1", "tabs": [
            {"id": "a", "url": "https://a.example", "pinned": False, "group": None, "profile": "p1"},
            {"id": "b", "url": "https://b.example", "pinned": False, "group": None, "profile": "p2"},
            {"id": "c", "url": "ardia://settings", "pinned": False, "group": None, "profile": "p1"},
            {"id": 5, "url": "https://d.example", "pinned": False, "group": None},
        ]}
        self.assertEqual([t["id"] for t in ai.loose_tabs(window)], ["a"])


class Tidy(unittest.TestCase):
    def windows(self, n=5):
        tabs = [{"id": f"tab-{i}", "url": f"https://site{i}.example/path?q=1", "title": f"Tab {i}", "pinned": False, "group": None, "profile": "p"} for i in range(1, n + 1)]
        return [{"id": "main", "kind": "normal", "focused": True, "profile": "p", "tabs": tabs}]

    def test_applies_one_batch(self):
        ardia = FakeArdia(self.windows(), [(True, {"ok": True, "applied": 2, "results": [{"label": "Work", "group": "g1"}, {"label": "Fun", "group": "g2"}]}, "")])
        model = FakeModel('{"folders":[{"name":"Work","icon":"\U0001F4BC","color":"blue","tabs":[1,2]},{"name":"Fun","icon":"x","color":"red","tabs":[3,4]}]}')
        result = ai.run_tidy(ardia, model)
        self.assertEqual(len(ardia.applied), 1)
        self.assertEqual(len(ardia.applied[0]), 2)
        self.assertEqual(result["summary"], "Tidied 4 tabs into 2 folders: Work, Fun")

    def test_retries_once_without_icons_when_the_icon_is_refused(self):
        refused = (False, None, "Operation 0: icon must be an emoji from Ardia's picker")
        ardia = FakeArdia(self.windows(), [refused, (True, {"ok": True, "applied": 1, "results": [{"label": "Work"}]}, "")])
        model = FakeModel({"folders": [{"name": "Work", "icon": "\U0001FAE8", "color": "blue", "tabs": [1, 2]}]})
        ai.run_tidy(ardia, model)
        self.assertEqual(len(ardia.applied), 2)
        self.assertIn("icon", ardia.applied[0][0])
        self.assertNotIn("icon", ardia.applied[1][0])

    def test_other_refusals_are_errors_without_retry(self):
        ardia = FakeArdia(self.windows(), [(False, None, "Operation 0: tab-1 isn't there")])
        model = FakeModel({"folders": [{"name": "Work", "icon": "\U0001F4BC", "tabs": [1, 2]}]})
        with self.assertRaises(ai.AiError):
            ai.run_tidy(ardia, model)
        self.assertEqual(len(ardia.applied), 1)

    def test_dry_run_changes_nothing(self):
        ardia = FakeArdia(self.windows(), [])
        result = ai.run_tidy(ardia, FakeModel({"folders": [{"name": "Work", "tabs": [1, 2]}]}), dry_run=True)
        self.assertEqual(ardia.applied, [])
        self.assertEqual(result["ops"][0]["tabs"], ["tab-1", "tab-2"])

    def test_too_few_tabs_never_calls_the_model(self):
        model = FakeModel({})
        result = ai.run_tidy(FakeArdia(self.windows(2), []), model)
        self.assertEqual(model.calls, [])
        self.assertIn("Nothing to tidy", result["summary"])


class JsonExtraction(unittest.TestCase):
    def test_plain_fenced_and_prosy(self):
        want = {"folders": [{"name": "A", "tabs": [1]}]}
        for text in [
            json.dumps(want),
            "```json\n" + json.dumps(want) + "\n```",
            "```\n" + json.dumps(want) + "```",
            "Sure! Here is the plan:\n\n" + json.dumps(want) + "\n\nLet me know {if} you need more.",
            "Plan [draft]: " + json.dumps(want),
        ]:
            self.assertEqual(ai.extract_json(text), want, text)

    def test_no_json_is_an_error(self):
        for text in ["", "   ", "I can't help with that.", "{broken"]:
            with self.assertRaises(ai.AiError):
                ai.extract_json(text)

    def test_claude_envelope(self):
        envelope = json.dumps({"type": "result", "is_error": False, "result": "```json\n{\"ok\": true}\n```"})
        self.assertEqual(ai.extract_json(ai.parse_claude_envelope(envelope)), {"ok": True})
        listed = json.dumps([{"type": "system"}, {"type": "result", "is_error": False, "result": "{\"n\": 1}"}])
        self.assertEqual(ai.extract_json(ai.parse_claude_envelope(listed)), {"n": 1})
        with self.assertRaises(ai.AiError):
            ai.parse_claude_envelope(json.dumps({"is_error": True, "result": "Not logged in"}))


class MessyNames(unittest.TestCase):
    def test_detects_messy_names(self):
        for name in [
            "download (3).pdf",
            "Download.pdf",
            "file_12.zip",
            "untitled.txt",
            "3f2a9b8c7d1e4f5a6b7c8d9e.pdf",
            "c0ffee12-3456-4789-abcd-ef0123456789.png",
            "Annual%20Report%202024.pdf",
            "my+tax+return.pdf",
            "1701234567890.jpg",
            "AbX93kLp02QzT7.pdf",
            "image (2).png",
            "report-a8f3c91e2b7d4e6f.csv",
        ]:
            self.assertIsNotNone(ai.messy_reason(name), name)

    def test_leaves_good_names_alone(self):
        for name in [
            "Lisbon trip itinerary.pdf",
            "invoice-2024-03.pdf",
            "Q3report2024final.xlsx",
            "report (1).pdf",
            "photo of the beach.jpg",
            ".hidden",
            "big.iso.crdownload",
            "archive.tar.gz",
            "IMG_2024.heic",
        ]:
            self.assertIsNone(ai.messy_reason(name), name)

    def test_since_parsing(self):
        self.assertEqual(ai.parse_since("7d"), 7 * 86400)
        self.assertEqual(ai.parse_since("12h"), 12 * 3600)
        self.assertEqual(ai.parse_since("2w"), 14 * 86400)
        self.assertIsNone(ai.parse_since("all"))
        with self.assertRaises(ai.AiError):
            ai.parse_since("yesterday")


class Renames(unittest.TestCase):
    def items(self, *names):
        return [{"name": n, "path": "/x/" + n, "reason": "generic name"} for n in names]

    def test_collisions_get_numbered(self):
        items = self.items("download (3).pdf", "download (4).pdf", "file.pdf")
        raw = {"renames": [{"file": 1, "name": "Tax Return"}, {"file": 2, "name": "Tax Return.pdf"}, {"file": 3, "name": "Tax Return"}]}
        plan = ai.plan_renames(items, raw, ["download (3).pdf", "download (4).pdf", "file.pdf", "Tax Return.pdf"])
        self.assertEqual([p["to"] for p in plan], ["Tax Return (2).pdf", "Tax Return (3).pdf", "Tax Return (4).pdf"])

    def test_hostile_names_are_cleaned(self):
        items = self.items("a1.pdf", "a2.pdf", "a3.pdf", "a4.pdf", "a5.tar.gz", "a6.pdf")
        raw = {"renames": [
            {"file": 1, "name": "../../etc/passwd"},
            {"file": 2, "name": "x" * 500},
            {"file": 3, "name": "..."},
            {"file": 4, "name": "Re\u202eport\x00\n"},
            {"file": 5, "name": "Backup.tar.gz"},
            {"file": 99, "name": "Ghost"},
            {"file": 1, "name": "Again"},
            {"file": "6", "name": "C:\\Windows\\Notes"},
        ]}
        plan = {p["from"]: p["to"] for p in ai.plan_renames(items, raw, [])}
        self.assertEqual(plan["a1.pdf"], "etc passwd.pdf")
        self.assertEqual(len(plan["a2.pdf"]), ai.MAX_FILE_NAME)
        self.assertTrue(plan["a2.pdf"].endswith(".pdf"))
        self.assertNotIn("a3.pdf", plan)
        self.assertEqual(plan["a4.pdf"], "Report.pdf")
        self.assertEqual(plan["a5.tar.gz"], "Backup.tar.gz")
        self.assertEqual(plan["a6.pdf"], "C Windows Notes.pdf")
        for target in plan.values():
            self.assertNotIn("/", target)
            self.assertNotIn("\\", target)

    def test_numbered_suffix_stays_within_the_limit(self):
        stem = "y" * (ai.MAX_FILE_NAME - 4)
        name = ai.unique_name(stem, ".pdf", {stem + ".pdf"})
        self.assertLessEqual(len(name), ai.MAX_FILE_NAME)
        self.assertTrue(name.endswith(" (2).pdf"))

    def test_apply_never_overwrites(self):
        with tempfile.TemporaryDirectory() as folder:
            for name, body in [("download (3).pdf", b"new"), ("Tax Return.pdf", b"old")]:
                with open(os.path.join(folder, name), "wb") as fh:
                    fh.write(body)
            target = ai.rename_no_overwrite(folder, "download (3).pdf", "Tax Return.pdf")
            self.assertEqual(target, "Tax Return (2).pdf")
            with open(os.path.join(folder, "Tax Return.pdf"), "rb") as fh:
                self.assertEqual(fh.read(), b"old")
            self.assertEqual(sorted(os.listdir(folder)), ["Tax Return (2).pdf", "Tax Return.pdf"])

    def test_run_downloads_end_to_end_with_a_fake_model(self):
        with tempfile.TemporaryDirectory() as folder:
            for name in ["download (3).pdf", "Good name.pdf", "old-3f2a9b8c7d1e4f5a6b.txt"]:
                with open(os.path.join(folder, name), "w") as fh:
                    fh.write("Lisbon itinerary\nDay 1")
            stale = os.path.join(folder, "old-3f2a9b8c7d1e4f5a6b.txt")
            os.utime(stale, (time.time() - 30 * 86400,) * 2)
            model = FakeModel({"renames": [{"file": 1, "name": "Lisbon Itinerary"}]})
            dry = ai.run_downloads(folder, "7d", model)
            self.assertEqual(dry["messy"], 1)
            self.assertIn("download (3).pdf", os.listdir(folder))
            self.assertNotIn("Lisbon itinerary", model.calls[0][1])
            done = ai.run_downloads(folder, "all", FakeModel({"renames": [{"file": 1, "name": "Lisbon Itinerary"}, {"file": 2, "name": "Lisbon Notes"}]}), apply=True)
            self.assertTrue(all(step["done"] for step in done["renames"]))
            self.assertEqual(sorted(os.listdir(folder)), ["Good name.pdf", "Lisbon Itinerary.pdf", "Lisbon Notes.txt"])

    def test_pdf_title_hint(self):
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "x.pdf")
            with open(path, "wb") as fh:
                fh.write(b"%PDF-1.4\n1 0 obj << /Title (Quarterly \\(Q3\\) Report) /Author (me) >> endobj")
            self.assertEqual(ai.pdf_title(path), "Quarterly (Q3) Report")


class Backends(unittest.TestCase):
    def test_claude_command_disables_tools(self):
        cmd = ai.claude_command("claude", "haiku", "SYS")
        self.assertEqual(cmd[:4], ["claude", "-p", "--output-format", "json"])
        self.assertIn("--model", cmd)
        self.assertEqual(cmd[cmd.index("--tools") + 1], "")
        self.assertEqual(cmd[cmd.index("--system-prompt") + 1], "SYS")
        self.assertIn("--no-session-persistence", cmd)
        self.assertNotIn("--tools", ai.claude_command("claude", "haiku", "SYS", minimal=True))

    def test_codex_command(self):
        cmd = ai.codex_command("codex", "gpt-5-mini", "/w", "/w/s.json", "/w/o.txt")
        self.assertEqual(cmd[:2], ["codex", "exec"])
        for flag in ("--skip-git-repo-check", "--ephemeral", "--output-schema", "-o"):
            self.assertIn(flag, cmd)
        self.assertEqual(cmd[cmd.index("--sandbox") + 1], "read-only")
        self.assertEqual(cmd[-1], "-")

    def test_prompt_goes_through_stdin_not_argv(self):
        seen = []

        def run(cmd, stdin_text, timeout, cwd=None):
            seen.append((cmd, stdin_text, timeout, cwd))
            return completed(json.dumps({"is_error": False, "result": "{\"ok\": 1}"}))

        model = ai.Model("claude", "haiku", {}, timeout=12, run=run)
        self.assertEqual(model.ask("SYS", "TAB LIST", {}, "x"), {"ok": 1})
        cmd, stdin_text, timeout, cwd = seen[0]
        self.assertNotIn("TAB LIST", " ".join(cmd))
        self.assertEqual(stdin_text, "TAB LIST")
        self.assertEqual(timeout, 12)
        self.assertNotEqual(cwd, os.getcwd())

    def test_claude_falls_back_to_minimal_flags(self):
        calls = []

        def run(cmd, stdin_text, timeout, cwd=None):
            calls.append(cmd)
            if len(calls) == 1:
                return completed(stderr="error: unknown option '--tools'", code=1)
            return completed(json.dumps({"result": "{\"ok\": 2}"}))

        self.assertEqual(ai.Model("claude", "haiku", {}, run=run).ask("SYS", "P", {}, "x"), {"ok": 2})
        self.assertNotIn("--tools", calls[1])

    def test_codex_reads_the_last_message_file(self):
        def run(cmd, stdin_text, timeout, cwd=None):
            with open(cmd[cmd.index("-o") + 1], "w") as fh:
                fh.write("{\"folders\": []}")
            with open(cmd[cmd.index("--output-schema") + 1]) as fh:
                self.assertIn("folders", fh.read())
            return completed("")

        self.assertEqual(ai.Model("codex", None, {}, run=run).ask("SYS", "P", ai.TIDY_SCHEMA, "x"), {"folders": []})

    def test_openai_body_key_from_env_and_schema_fallback(self):
        sent = []

        def http(url, body, key, timeout):
            sent.append((url, body, key))
            if "response_format" in body:
                raise ai.AiError("400: response_format json_schema unsupported")
            return {"choices": [{"message": {"content": "{\"ok\": 3}"}}]}

        config = {"baseUrl": "http://127.0.0.1:8317/v1/", "apiKeyEnv": "MY_KEY"}
        model = ai.Model("openai", "gpt-5-mini", config, http=http, env={"MY_KEY": "sk-test"})
        self.assertEqual(model.ask("SYS", "P", ai.TIDY_SCHEMA, "tab_folders"), {"ok": 3})
        self.assertEqual(sent[0][0], "http://127.0.0.1:8317/v1/chat/completions")
        self.assertEqual(sent[0][1]["response_format"]["json_schema"]["schema"], ai.TIDY_SCHEMA)
        self.assertEqual(sent[0][2], "sk-test")
        self.assertNotIn("response_format", sent[1][1])

    def test_openai_needs_a_key_for_remote_endpoints(self):
        model = ai.Model("openai", "m", {"baseUrl": "https://api.example.com/v1"}, http=lambda *a: {}, env={})
        with self.assertRaises(ai.AiError):
            model.ask("S", "P", {}, "x")

    def test_backend_resolution_order(self):
        none = lambda name: None
        self.assertEqual(ai.resolve_backend("codex", {"backend": "claude"}, {"ARDEWA_AI_BACKEND": "openai"}, none)[0], "codex")
        self.assertEqual(ai.resolve_backend(None, {"backend": "claude"}, {"ARDEWA_AI_BACKEND": "openai"}, none)[0], "openai")
        self.assertEqual(ai.resolve_backend(None, {"backend": "claude"}, {}, none)[0], "claude")
        self.assertEqual(ai.resolve_backend(None, {}, {}, lambda n: "/bin/codex" if n == "codex" else None)[0], "codex")
        self.assertEqual(ai.resolve_backend(None, {}, {"ARDEWA_AI_API_KEY": "k"}, none)[0], "openai")
        with self.assertRaises(ai.AiError):
            ai.resolve_backend(None, {}, {}, none)
        with self.assertRaises(ai.AiError):
            ai.resolve_backend(None, {"backend": "gemini"}, {}, none)
        self.assertEqual(ai.resolve_model(None, "claude", {}, {}), "haiku")
        self.assertEqual(ai.resolve_model(None, "claude", {"model": "sonnet"}, {"ARDEWA_AI_MODEL": "opus"}), "opus")

    def test_config_file(self):
        with tempfile.TemporaryDirectory() as home:
            os.makedirs(os.path.join(home, "ardewa"))
            path = os.path.join(home, "ardewa", "ai.json")
            self.assertEqual(ai.load_config({"XDG_CONFIG_HOME": home})[0], {})
            with open(path, "w") as fh:
                fh.write('{"backend": "openai"}')
            self.assertEqual(ai.load_config({"XDG_CONFIG_HOME": home}), ({"backend": "openai"}, path))
            with open(path, "w") as fh:
                fh.write("[1")
            with self.assertRaises(ai.AiError):
                ai.load_config({"XDG_CONFIG_HOME": home})

    def test_ardia_calls_pass_data_dir(self):
        seen = []

        def run(cmd, stdin_text, timeout, cwd=None):
            seen.append((cmd, stdin_text))
            return completed(json.dumps({"ok": True, "applied": 1}) if cmd[1] == "apply" else "[]")

        ardia = ai.Ardia("/d", binary="/bin/ardia", run=run)
        ardia.windows()
        self.assertTrue(ardia.apply([{"op": "group.create"}])[0])
        self.assertEqual(seen[0][0], ["/bin/ardia", "windows", "--json", "--data-dir", "/d"])
        self.assertEqual(seen[1][0], ["/bin/ardia", "apply", "--json", "-", "--data-dir", "/d"])
        self.assertEqual(json.loads(seen[1][1]), {"ops": [{"op": "group.create"}]})


class Watch(unittest.TestCase):
    def test_debounce_coalesces_bursts(self):
        d = ai.Debouncer(quiet=0.5)
        self.assertTrue(d.request(10.0))
        self.assertTrue(d.request(10.2))
        self.assertFalse(d.due(10.5))
        self.assertTrue(d.due(10.7))

    def test_requests_while_running_are_ignored(self):
        d = ai.Debouncer(quiet=0.5)
        d.request(1.0)
        d.start()
        self.assertFalse(d.request(2.0))
        self.assertFalse(d.due(9.0))
        d.finish(5.0)
        self.assertFalse(d.request(4.9))
        self.assertFalse(d.due(9.0))
        self.assertTrue(d.request(5.1))
        self.assertTrue(d.due(5.7))

    def test_event_filter(self):
        self.assertTrue(ai.is_tidy_request('{"event":"settings.changed","time":1,"data":{"keys":["aiTidyRequest"]}}'))
        self.assertTrue(ai.is_tidy_request('{"event":"settings.changed","data":{"keys":["compactToolbar","aiTidyRequest"]}}'))
        for line in ['{"event":"settings.changed","data":{"keys":["compactToolbar"]}}', '{"event":"tab.opened","data":{"keys":["aiTidyRequest"]}}', "garbage", "", '{"event":"settings.changed","data":{"keys":"aiTidyRequest"}}', "[]"]:
            self.assertFalse(ai.is_tidy_request(line), line)

    def test_backoff(self):
        delay, backoff = 1.0, 1.0
        delays = []
        for _ in range(7):
            delay, backoff = ai.reconnect_delay(backoff, 2)
            delays.append(delay)
        self.assertEqual(delays, [1, 2, 4, 8, 16, 30, 30])
        self.assertEqual(ai.reconnect_delay(30.0, 45)[0], 1.0)

    def test_loop_with_recorded_events(self):
        class Proc:
            def __init__(self, lines, code):
                self.stdout = io.StringIO("".join(line + "\n" for line in lines))
                self.stderr = io.StringIO("connection dropped")
                self.code = code

            def wait(self, timeout=None):
                return self.code

            def poll(self):
                return self.code

        request = '{"event":"settings.changed","data":{"keys":["aiTidyRequest"]}}'
        other = '{"event":"settings.changed","data":{"keys":["compactToolbar"]}}'
        procs = [Proc([request, request, other], 2), Proc([other], 2), Proc([request], 2)]
        tidies, logs, sleeps = [], [], []

        def spawn(ardia):
            return procs.pop(0)

        def tidy():
            tidies.append(1)
            return "Tidied"

        ai.watch_loop(None, tidy, logs.append, spawn=spawn, sleep=sleeps.append, debouncer=ai.Debouncer(quiet=0), stop=lambda: not procs and len(sleeps) >= 3)
        self.assertEqual(len(tidies), 2)
        self.assertEqual(sleeps, [1.0, 2.0, 4.0])
        self.assertTrue(any("reconnecting" in line for line in logs))

    def test_loop_survives_a_failing_tidy(self):
        class Proc:
            stdout = io.StringIO('{"event":"settings.changed","data":{"keys":["aiTidyRequest"]}}\n')
            stderr = io.StringIO("")

            def wait(self, timeout=None):
                return 0

            def poll(self):
                return 0

        logs = []
        procs = [Proc()]

        def tidy():
            raise RuntimeError("boom")

        ai.watch_loop(None, tidy, logs.append, spawn=lambda a: procs.pop(0), sleep=lambda s: None, debouncer=ai.Debouncer(quiet=0), stop=lambda: not procs and any("reconnecting" in l for l in logs))
        self.assertTrue(any("tidy failed: boom" in line for line in logs))


class Cli(unittest.TestCase):
    def test_help_and_bad_backend(self):
        tool = os.path.join(HERE, "ardewa-ai")
        out = subprocess.run(["python3", "-I", tool, "--help"], capture_output=True, text=True, timeout=30)
        self.assertEqual(out.returncode, 0)
        self.assertIn("tidy", out.stdout)
        bad = subprocess.run(["python3", "-I", tool, "tidy", "--backend", "gemini"], capture_output=True, text=True, timeout=30)
        self.assertEqual(bad.returncode, 2)


if __name__ == "__main__":
    unittest.main()

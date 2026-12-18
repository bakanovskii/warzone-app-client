"""Offline checks for survey preview and safe re-runs."""

import io
import json
import sys
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import telegram_survey as survey


class SurveyTest(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.name, self.polls = survey.load_survey(survey.HERE / "survey.json", "2,1")
        self.output = io.StringIO()
        self.enterContext(redirect_stdout(self.output))
        self.api = self.enterContext(patch.object(survey, "api"))
        self.enterContext(patch.object(survey.time, "sleep"))

    def post(self):
        survey.publish("token", "@example", 5, self.name, self.polls, self.root)

    def test_preview_offline(self):
        for name in ("survey.json", "survey_after.json"):
            args = ["survey", "--file", str(survey.HERE / name), "--only", "3,1"]
            with patch.object(sys, "argv", args), patch.object(survey.getpass, "getpass") as prompt:
                survey.main()
                prompt.assert_not_called()
        self.api.assert_not_called()
        text = self.output.getvalue()
        self.assertEqual(text.count("Ничего не отправлено"), 2)
        self.assertLess(text.index("\n3."), text.index("\n1."))
        self.assertNotIn("\n2.", text)

    def test_invalid_selection_and_duplicate_options(self):
        for ids in ("1,1", "999", "abc", ""):
            with self.assertRaises(ValueError):
                survey.load_survey(survey.HERE / "survey.json", ids)
        path = self.root / "bad.json"
        bad = {"id": 1, "question": "?", "options": ["Да", " да "]}
        path.write_text(json.dumps({"campaign": "a", "polls": [bad]}))
        with self.assertRaises(ValueError):
            survey.load_survey(path, None)

    def test_anonymous_polls_and_resume(self):
        chat = {"id": -100}
        message = {"message_id": 12, "poll": {"id": "p"}}
        self.api.side_effect = [chat, message, message, chat]
        self.post()
        self.post()
        self.assertEqual(self.api.call_count, 4)
        _, method, payload = self.api.call_args_list[1].args
        self.assertEqual(method, "sendPoll")
        self.assertTrue(payload["is_anonymous"])
        self.assertTrue(payload["allows_multiple_answers"])
        self.assertIn("text", payload["options"][0])
        self.assertEqual((payload["chat_id"], payload["message_thread_id"]), (-100, 5))
        self.assertFalse(self.api.call_args_list[2].args[2]["allows_multiple_answers"])

    def test_rejection_can_retry_but_unknown_outcome_blocks(self):
        chat = {"id": -100}
        self.api.side_effect = [chat, survey.Rejected("denied"), chat, SystemExit("lost"), chat]
        with self.assertRaises(survey.Rejected):
            self.post()
        self.assertFalse(list(self.root.rglob("*.json")))
        with self.assertRaisesRegex(SystemExit, "lost"):
            self.post()
        with self.assertRaisesRegex(SystemExit, "Проверьте чат"):
            self.post()
        self.assertEqual(self.api.call_count, 5)

import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from connections import chat, google_login, share, validate
from runtime import configure_unix
from store import Store
from updates import install_version


class DesktopTests(unittest.TestCase):
    def test_local_history_survives_restart_and_is_scoped(self):
        with TemporaryDirectory() as folder:
            path = Path(folder) / "history.db"
            store = Store(path)
            user = store.password("Avery", "a long test password", True)
            task = store.append(user, None, "user", "Review release", "ChatGPT", "example")
            store.append(user, task, "assistant", "Done", "ChatGPT", "example")
            store.update(user, "Avery D", "Dark", "Be concise.")
            store.db.close()
            store = Store(path)
            self.assertEqual(user, store.password("avery", "a long test password"))
            self.assertEqual(store.profile(user)["theme"], "Dark")
            self.assertEqual(len(store.messages(user, task)), 2)
            with self.assertRaises(ValueError):
                store.password("avery", "wrong")
            other = store.google({"sub": "123", "name": "Avery", "email": "a@example.com"})
            self.assertFalse(list(store.recent(other)))
            self.assertFalse(store.messages(other, task))
            with self.assertRaises(ValueError):
                store.append(other, task, "user", "test", "ChatGPT", "example")
            store.db.close()

    def test_older_desktop_cannot_replace_a_newer_cli(self):
        with TemporaryDirectory() as folder, patch("updates.data_dir", return_value=Path(folder)):
            source = Path(folder, "source")
            source.write_bytes(b"new")
            install_version(source, "v1.10.0")
            source.write_bytes(b"old")
            self.assertEqual(install_version(source, "1.9.0"), "v1.10.0")
            self.assertEqual(next(Path(folder, "bin").iterdir()).read_bytes(), b"new")

    def test_environment_setup_is_repeatable(self):
        with TemporaryDirectory() as folder, patch.object(Path, "home", return_value=Path(folder)), patch.dict(os.environ, SHELL="/bin/sh"):
            profile = Path(folder, ".profile")
            profile.write_text("export EXISTING=1\n")
            for _ in range(2):
                configure_unix(Path(folder, "my bin"), str(Path(folder, ".crane-trust")))
            self.assertEqual(profile.read_text().count("# Landscape Desktop"), 1)
            self.assertTrue(profile.read_text().startswith("export EXISTING=1\n"))

    def test_google_sign_in_reports_missing_client_without_opening_a_picker(self):
        with TemporaryDirectory() as folder, patch.dict(os.environ, {"LANDSCAPE_GOOGLE_CLIENT_FILE": ""}):
            with self.assertRaisesRegex(ValueError, "Google sign-in is not configured"):
                google_login(Path(folder) / "missing-client.json")

    @patch("connections.InstalledAppFlow.from_client_config")
    def test_google_sign_in_opens_the_system_browser(self, from_client_config):
        with TemporaryDirectory() as folder:
            client = Path(folder) / "client.json"
            client.write_text('{"installed":{"client_id":"test","client_secret":"test"}}')
            flow = from_client_config.return_value
            response = flow.authorized_session.return_value.get.return_value
            response.json.return_value = {"sub": "123", "email": "test@example.com", "email_verified": True}
            info = google_login(client)
        from_client_config.assert_called_once()
        flow.run_local_server.assert_called_once_with(host="127.0.0.1", port=0, timeout_seconds=120,
                                                     authorization_prompt_message=None, open_browser=True)
        self.assertEqual(info["sub"], "123")

    @patch("connections.post")
    @patch("connections.credentials", return_value=["secret"])
    def test_chat_uses_selected_model_and_instructions(self, credentials, post):
        post.return_value.json.return_value = {"choices": [{"message": {"content": "done"}}]}
        answer = chat("local:test", "ChatGPT", "chosen-model", [{"role":"user", "body":"test"}], "concise")
        self.assertEqual(answer, "done")
        url, headers, body = post.call_args.args
        self.assertEqual(body["model"], "chosen-model")
        self.assertEqual(body["messages"][0], {"role":"system", "content":"concise"})
        self.assertEqual(headers["Authorization"], "Bearer secret")

    @patch("connections.post")
    @patch("connections.credentials", return_value=["https://example.org/hook"])
    def test_teams_shares_only_the_selected_reply(self, credentials, post):
        share("local:test", "Microsoft Teams", "one reply")
        self.assertEqual(post.call_args.args[2]["attachments"][0]["content"]["body"][0]["text"], "one reply")
        with self.assertRaises(ValueError):
            validate("Slack", ["http://insecure.example"])


import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit, quote

import keyring
import requests
from google_auth_oauthlib.flow import InstalledAppFlow


MODELS = {
    "ChatGPT": ["gpt-4.1", "gpt-4.1-mini"],
    "Claude": ["claude-sonnet-4-6", "claude-opus-4-6"],
    "Grok": ["grok-4", "grok-3-mini"],
    "Gemini": ["gemini-2.5-flash", "gemini-2.5-pro"],
    "Copilot": ["gpt-5", "claude-sonnet-4.6"],
}
FIELDS = {name: ["API key"] for name in MODELS if name != "Copilot"}
FIELDS.update({"Slack": ["Incoming webhook URL"], "Microsoft Teams": ["Workflow webhook URL"],
               "WhatsApp": ["Access token", "Phone number ID", "Recipient with country code", "Graph API version"]})


def credentials(account, name, values=None):
    namespace = "Landscape Desktop/" + account
    if values is not None:
        keyring.set_password(namespace, name, json.dumps(values))
    return json.loads(keyring.get_password(namespace, name) or "[]")


def google_client_path():
    return Path(os.environ.get("LANDSCAPE_GOOGLE_CLIENT_FILE") or
                Path(getattr(sys, "_MEIPASS", Path(__file__).parent)) / "google-client.json")


def google_login(client_file=None):
    path = Path(client_file) if client_file else google_client_path()
    if not path.is_file():
        raise ValueError("Google sign-in is not configured in this build. Configure a Google Desktop OAuth client with LANDSCAPE_GOOGLE_CLIENT_FILE, or create a local account.")
    config = json.loads(path.read_text(encoding="utf-8-sig"))["installed"]
    flow = InstalledAppFlow.from_client_config({"installed": {
        "client_id": config["client_id"], "client_secret": config["client_secret"],
        "auth_uri": "https://accounts.google.com/o/oauth2/auth",
        "token_uri": "https://oauth2.googleapis.com/token"}},
        scopes=["openid", "https://www.googleapis.com/auth/userinfo.email", "https://www.googleapis.com/auth/userinfo.profile"],
        autogenerate_code_verifier=True)
    flow.run_local_server(host="127.0.0.1", port=0, timeout_seconds=120,
                          authorization_prompt_message=None, open_browser=True)
    response = flow.authorized_session().get("https://openidconnect.googleapis.com/v1/userinfo", timeout=20)
    response.raise_for_status()
    info = response.json()
    if not info.get("email_verified") or not info.get("sub"):
        raise ValueError("Google could not verify this account.")
    return info


def post(url, headers, payload):
    try:
        response = requests.post(url, headers=headers, json=payload, timeout=(10, 100), allow_redirects=False)
    except requests.RequestException:
        raise ValueError("Connection failed. Check your network and try again.") from None
    if not 200 <= response.status_code < 300:
        raise ValueError(f"Service returned HTTP {response.status_code}. Check the connection, model, and account permissions.")
    return response


def chat(account, provider, model, history, instructions):
    messages = [dict(role=m["role"], content=m["body"]) for m in history if m["role"] in ("assistant", "user")]
    if provider == "Copilot":
        executable = shutil.which("copilot.exe" if os.name == "nt" else "copilot")
        if not executable:
            raise ValueError("Install the native GitHub Copilot CLI and sign in with copilot login.")
        prompt = instructions + "\n" + "\n".join(m["role"] + ": " + m["content"] for m in messages)
        with tempfile.TemporaryDirectory() as cwd:
            result = subprocess.run([executable, "--model", model, "-s", "--deny-tool", "*",
                                    "--no-custom-instructions", "-p", prompt], cwd=cwd, capture_output=True,
                                    stdin=subprocess.DEVNULL, encoding="utf8", errors="replace", timeout=120)
        if result.returncode:
            raise ValueError("Copilot could not complete the chat. Check CLI sign-in and model access.")
        return result.stdout.strip()
    keys = credentials(account, provider)
    if not keys:
        raise ValueError(f"Connect {provider} in Profile → Integrations.")
    key = keys[0]
    if provider == "Claude":
        data = post("https://api.anthropic.com/v1/messages", {"x-api-key": key, "anthropic-version": "2023-06-01"},
                    dict(model=model, messages=messages, system=instructions, max_tokens=4096)).json()
        return "\n".join(b["text"] for b in data["content"] if b["type"] == "text")
    if provider == "Gemini":
        parts = [{"role": "model" if m["role"] == "assistant" else "user",
                  "parts": [{"text": m["content"]}]} for m in messages]
        payload = {"contents": parts}
        if instructions:
            payload["systemInstruction"] = {"parts": [{"text": instructions}]}
        data = post("https://generativelanguage.googleapis.com/v1beta/models/" + quote(model, safe="") + ":generateContent",
                    {"x-goog-api-key": key}, payload).json()
        return "\n".join(p["text"] for p in data["candidates"][0]["content"]["parts"] if "text" in p)
    if instructions:
        messages.insert(0, {"role": "system", "content": instructions})
    host = {"ChatGPT": "api.openai.com", "Grok": "api.x.ai"}[provider]
    return post("https://" + host + "/v1/chat/completions", {"Authorization": "Bearer " + key},
                dict(model=model, messages=messages)).json()["choices"][0]["message"]["content"]


def validate(name, values):
    if not all(values) or len(values) != len(FIELDS[name]):
        raise ValueError("Fill in every connection field.")
    if name in ("Slack", "Microsoft Teams"):
        url = urlsplit(values[0])
        if url.scheme != "https" or not url.hostname or url.username or url.password:
            raise ValueError("Enter an HTTPS webhook URL.")
    if name == "WhatsApp" and not (values[1].isdigit() and values[2].isdigit() and re.fullmatch(r"v\d+\.\d+", values[3])):
        raise ValueError("Use numeric phone IDs and recipient, and a Graph API version such as v23.0.")


def share(account, channel, body):
    values = credentials(account, channel)
    validate(channel, values)
    if channel == "Slack":
        post(values[0], {}, {"text": body})
    elif channel == "Microsoft Teams":
        card = {"type": "AdaptiveCard", "version": "1.2", "body": [{"type": "TextBlock", "text": body, "wrap": True}]}
        post(values[0], {}, {"type": "message", "attachments": [{"contentType": "application/vnd.microsoft.card.adaptive", "content": card}]})
    else:
        token, phone, recipient, version = values
        post(f"https://graph.facebook.com/{version}/{phone}/messages", {"Authorization": "Bearer " + token},
             {"messaging_product": "whatsapp", "to": recipient, "type": "text", "text": {"body": body}})


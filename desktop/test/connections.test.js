const assert = require("node:assert/strict");
const { test } = require("node:test");
const { MODELS, chat, share, validateConnection } = require("../connections");
const { compareVersions, installVersion, parseVersion } = require("../updates");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

test("supported model identifiers remain mapped to their providers", () => {
  assert.ok(MODELS.ChatGPT.includes("gpt-4.1"));
  assert.ok(MODELS.Claude.includes("claude-sonnet-4-6"));
  assert.ok(MODELS.Gemini.includes("gemini-2.5-flash"));
});

test("webhook integrations require an HTTPS URL without embedded credentials", () => {
  assert.throws(() => validateConnection("Slack", ["http://hooks.example.test/x"]), /HTTPS/);
  assert.throws(() => validateConnection("Microsoft Teams", ["https://user:pass@example.test/x"]), /HTTPS/);
  assert.doesNotThrow(() => validateConnection("Slack", ["https://hooks.example.test/x"]));
});

test("WhatsApp requires numeric identifiers and a versioned Graph API release", () => {
  assert.throws(() => validateConnection("WhatsApp", ["token", "abc", "123", "v23.0"]), /numeric/);
  assert.throws(() => validateConnection("WhatsApp", ["token", "123", "123", "latest"]), /numeric/);
  assert.doesNotThrow(() => validateConnection("WhatsApp", ["token", "123", "123", "v23.0"]));
});

test("Crane update version comparison handles stable semantic versions", () => {
  assert.equal(compareVersions("v1.10.0", "1.9.9"), 1);
  assert.equal(compareVersions("1.2.3", "v1.2.3"), 0);
  assert.throws(() => parseVersion("main"), /Invalid stable Crane version/);
});

test("Crane installation does not replace a newer CLI with an older one", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-crane-"));
  try {
    const first = path.join(directory, "first");
    const older = path.join(directory, "older");
    fs.writeFileSync(first, "newer binary");
    fs.writeFileSync(older, "older binary");
    assert.equal(installVersion(first, "1.10.0", directory), "1.10.0");
    assert.equal(installVersion(older, "1.9.9", directory), "1.10.0");
    const installed = path.join(directory, "bin", process.platform === "win32" ? "crane.exe" : "crane");
    assert.equal(fs.readFileSync(installed, "utf8"), "newer binary");
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("chat sends only the selected model, saved key, history, and personalization", async () => {
  const originalFetch = global.fetch;
  let request;
  global.fetch = async (url, options) => {
    request = { url, options, body: JSON.parse(options.body) };
    return {
      ok: true,
      headers: { get: () => "application/json" },
      json: async () => ({ choices: [{ message: { content: "Answer" } }] })
    };
  };
  try {
    const answer = await chat(
      "local:avery",
      "ChatGPT",
      "gpt-4.1-mini",
      [{ role: "user", body: "Question" }],
      "Be concise.",
      async (account, provider) => {
        assert.equal(account, "local:avery");
        assert.equal(provider, "ChatGPT");
        return ["test-api-key"];
      }
    );
    assert.equal(answer, "Answer");
    assert.equal(request.url, "https://api.openai.com/v1/chat/completions");
    assert.equal(request.options.headers.Authorization, "Bearer test-api-key");
    assert.equal(request.body.model, "gpt-4.1-mini");
    assert.deepEqual(request.body.messages[0], { role: "system", content: "Be concise." });
  } finally {
    global.fetch = originalFetch;
  }
});

test("Slack webhook text acknowledgments count as successful shares", async () => {
  const originalFetch = global.fetch;
  global.fetch = async () => ({
    ok: true,
    status: 200,
    headers: { get: () => "text/plain" }
  });
  try {
    await share("local:avery", "Slack", "Latest reply", async () => ["https://hooks.example.test/x"]);
  } finally {
    global.fetch = originalFetch;
  }
});

test("integration authorization requires the same verified Google subject and email", () => {
  const { verifyIdentity } = require("../oauth");
  const profile = { id: "google:123", email: "Person@example.com" };
  const info = { sub: "123", email: "person@example.com", email_verified: true };
  verifyIdentity(info, profile);
  for (const change of [{sub: "456"}, {email: "other@example.com"}, {email_verified: false}]) {
    assert.throws(() => verifyIdentity({...info, ...change}, profile));
  }
});

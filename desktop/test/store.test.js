const assert = require("node:assert/strict");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { test } = require("node:test");
const Database = require("better-sqlite3");
const { Store } = require("../store");

test("local accounts, profiles, and task history persist in the existing SQLite schema", () => {
  const first = new Store(":memory:");
  const account = first.password("Avery", "a long test password", true);
  const task = first.append(account, null, "user", "Review the release", "ChatGPT", "gpt-4.1");
  first.append(account, task, "assistant", "Looks good.", "ChatGPT", "gpt-4.1");
  first.updateProfile(account, "Avery D", "Dark", "Be concise.");
  assert.equal(first.password("avery", "a long test password"), account);
  assert.equal(first.profile(account).theme, "Dark");
  assert.equal(first.profile(account).instructions, "Be concise.");
  assert.equal(first.messages(account, task).length, 2);
  assert.equal(first.recent(account)[0].title, "Review the release");
  first.close();
});

test("accounts cannot read or append another account's tasks", () => {
  const store = new Store(":memory:");
  const owner = store.password("Owner", "one secure test password", true);
  const other = store.password("Other", "another secure password", true);
  const task = store.append(owner, null, "user", "Private task", "ChatGPT", "gpt-4.1");
  assert.deepEqual(store.messages(other, task), []);
  assert.throws(
    () => store.append(other, task, "user", "Cross-account access", "ChatGPT", "gpt-4.1"),
    /Task unavailable/
  );
  store.close();
});

test("Google accounts require a verified identity and are upserted", () => {
  const store = new Store(":memory:");
  assert.throws(() => store.google({ sub: "subject", email: "person@example.com" }), /could not verify/);
  const account = store.google({
    sub: "subject",
    email: "person@example.com",
    email_verified: true,
    name: "Person"
  });
  assert.equal(store.profile(account).name, "Person");
  assert.equal(store.google({
    sub: "subject",
    email: "new@example.com",
    email_verified: true,
    name: "Person"
  }), account);
  assert.equal(store.profile(account).email, "new@example.com");
  store.close();
});

test("registration validates passwords and does not reveal whether a login name exists", () => {
  const store = new Store(":memory:");
  assert.throws(() => store.password("Avery", "short", true), /at least 12/);
  store.password("Avery", "a long test password", true);
  assert.throws(() => store.password("Avery", "wrong password"), /Check your name and password/);
  assert.throws(() => store.password("Avery", "a long test password", true), /already uses this name/);
  store.close();
});

test("the Electron app opens existing desktop account and conversation databases", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-db-"));
  try {
    const filename = path.join(directory, "desktop.sqlite3");
    const password = "previous desktop password";
    const salt = crypto.randomBytes(16);
    const digest = crypto.scryptSync(password, salt, 64, {
      N: 2 ** 15, r: 8, p: 2, maxmem: 64 * 1024 * 1024
    });
    const legacy = new Database(filename);
    legacy.exec(`
      CREATE TABLE account(
        id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT DEFAULT '',
        salt BLOB, digest BLOB, theme TEXT DEFAULT 'Light', instructions TEXT DEFAULT ''
      );
      CREATE TABLE task(
        id INTEGER PRIMARY KEY, account TEXT NOT NULL REFERENCES account,
        title TEXT NOT NULL, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
      CREATE TABLE message(
        id INTEGER PRIMARY KEY, task INTEGER NOT NULL REFERENCES task,
        role TEXT NOT NULL, body TEXT NOT NULL, provider TEXT NOT NULL,
        model TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP
      );
    `);
    legacy.prepare("INSERT INTO account(id,name,salt,digest) VALUES(?,?,?,?)")
      .run("local:avery", "Avery", salt, digest);
    legacy.prepare("INSERT INTO task(id,account,title) VALUES(7,?,?)").run("local:avery", "Saved task");
    legacy.prepare("INSERT INTO message(task,role,body,provider,model) VALUES(?,?,?,?,?)")
      .run(7, "assistant", "Saved reply", "ChatGPT", "gpt-4.1");
    legacy.close();

    const migrated = new Store(filename);
    assert.equal(migrated.password("Avery", password), "local:avery");
    assert.equal(migrated.messages("local:avery", 7)[0].body, "Saved reply");
    migrated.close();
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("desktop sessions survive restart and end at the seven-day boundary or logout", t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "landscape-session-"));
  const filename = path.join(directory, "desktop.sqlite3");
  let store = new Store(filename);
  try {
    const account = store.password("Avery", "a long test password", true);
    const now = t.mock.method(Date, "now", () => 1000);
    const token = store.startSession(account);
    store.close();
    store = new Store(filename);
    const deadline = 1000 + 7 * 86400000;
    now.mock.mockImplementation(() => deadline - 1);
    assert.deepEqual(store.session(token), { account, expires: deadline });
    now.mock.mockImplementation(() => deadline);
    assert.equal(store.session(token), null);
    const fresh = store.startSession(account);
    assert.equal(store.session(token), null);
    store.endSession();
    assert.equal(store.session(fresh), null);
  } finally {
    store.close();
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

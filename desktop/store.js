const crypto = require("node:crypto");
const Database = require("better-sqlite3");

class Store {
  constructor(filename) {
    this.db = new Database(filename);
    this.db.pragma("foreign_keys = ON");
    this.db.exec(`
      CREATE TABLE IF NOT EXISTS account(
        id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT DEFAULT '',
        salt BLOB, digest BLOB, theme TEXT DEFAULT 'Light', instructions TEXT DEFAULT ''
      );
      CREATE TABLE IF NOT EXISTS task(
        id INTEGER PRIMARY KEY, account TEXT NOT NULL REFERENCES account,
        title TEXT NOT NULL, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
      CREATE TABLE IF NOT EXISTS message(
        id INTEGER PRIMARY KEY, task INTEGER NOT NULL REFERENCES task,
        role TEXT NOT NULL, body TEXT NOT NULL, provider TEXT NOT NULL,
        model TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP
      );
    `);
  }

  password(name, password, register = false) {
    const cleanName = String(name || "").trim();
    const secret = String(password || "");
    const identity = Store.identity(cleanName);

    if (register) {
      if (!cleanName || secret.length < 12) {
        throw new Error("Enter a name and a password of at least 12 characters.");
      }
      const salt = crypto.randomBytes(16);
      const digest = Store.derive(secret, salt);
      try {
        this.db.prepare("INSERT INTO account(id,name,salt,digest) VALUES(?,?,?,?)")
          .run(identity, cleanName, salt, digest);
      } catch (error) {
        if (error.code === "SQLITE_CONSTRAINT_PRIMARYKEY" || error.code === "SQLITE_CONSTRAINT_UNIQUE") {
          throw new Error("An account already uses this name.");
        }
        throw error;
      }
    } else {
      const account = this.profile(identity);
      if (!account || !account.salt || !account.digest
        || !crypto.timingSafeEqual(Store.derive(secret, account.salt), account.digest)) {
        throw new Error("Check your name and password.");
      }
    }
    return identity;
  }

  static derive(password, salt) {
    return crypto.scryptSync(password, salt, 64, {
      N: 2 ** 15,
      r: 8,
      p: 2,
      maxmem: 64 * 1024 * 1024
    });
  }

  static identity(name) {
    return `local:${String(name || "").trim().toLocaleLowerCase("en-US")}`;
  }

  google(info) {
    if (!info?.sub || !info?.email || !info.email_verified) {
      throw new Error("Google could not verify this account.");
    }
    const identity = `google:${info.sub}`;
    this.db.prepare(`
      INSERT INTO account(id,name,email) VALUES(?,?,?)
      ON CONFLICT(id) DO UPDATE SET email=excluded.email
    `).run(identity, info.name || info.email, info.email);
    return identity;
  }

  profile(account) {
    return this.db.prepare("SELECT * FROM account WHERE id=?").get(account) || null;
  }

  updateProfile(account, name, theme, instructions) {
    const displayName = String(name || "").trim();
    if (!displayName) throw new Error("Enter a display name.");
    if (!["Light", "Dark"].includes(theme)) throw new Error("Choose a valid theme.");
    const changed = this.db.prepare(
      "UPDATE account SET name=?,theme=?,instructions=? WHERE id=?"
    ).run(displayName, theme, String(instructions || ""), account);
    if (!changed.changes) throw new Error("Account unavailable.");
  }

  recent(account) {
    return this.db.prepare(
      "SELECT id,title,updated FROM task WHERE account=? ORDER BY updated DESC,id DESC"
    ).all(account);
  }

  messages(account, task) {
    if (task === null || task === undefined) return [];
    return this.db.prepare(`
      SELECT m.id,m.role,m.body,m.provider,m.model,m.created
      FROM message m JOIN task t ON m.task=t.id
      WHERE t.account=? AND t.id=? ORDER BY m.id
    `).all(account, task);
  }

  append(account, task, role, body, provider, model) {
    const transaction = this.db.transaction(() => {
      let taskId = task;
      if (taskId === null || taskId === undefined) {
        const title = String(body).trim().replace(/\s+/g, " ").slice(0, 70) || "New task";
        taskId = this.db.prepare("INSERT INTO task(account,title) VALUES(?,?)")
          .run(account, title).lastInsertRowid;
      }
      const updated = this.db.prepare(
        "UPDATE task SET updated=CURRENT_TIMESTAMP WHERE account=? AND id=?"
      ).run(account, taskId);
      if (!updated.changes) throw new Error("Task unavailable.");
      this.db.prepare(
        "INSERT INTO message(task,role,body,provider,model) VALUES(?,?,?,?,?)"
      ).run(taskId, role, body, provider, model);
      return Number(taskId);
    });
    return transaction();
  }

  close() {
    this.db.close();
  }
}

module.exports = { Store };

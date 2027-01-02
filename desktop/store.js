const crypto = require("node:crypto");
const Database = require("better-sqlite3");
const { Projects } = require("./projects");

class Store {
  constructor(filename) {
    this.db = new Database(filename);
    this.db.pragma("foreign_keys = ON");
    this.db.exec(`
      CREATE TABLE IF NOT EXISTS account(
        id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT DEFAULT '',
        salt BLOB, digest BLOB, theme TEXT DEFAULT 'Light', instructions TEXT DEFAULT ''
      );
      CREATE TABLE IF NOT EXISTS desktop_session(
        slot INTEGER PRIMARY KEY CHECK(slot=1), token_hash TEXT NOT NULL,
        account TEXT NOT NULL REFERENCES account, expires INTEGER NOT NULL
      );
      CREATE TABLE IF NOT EXISTS task(
        id INTEGER PRIMARY KEY, account TEXT NOT NULL REFERENCES account,
        title TEXT NOT NULL, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
      );
      CREATE TABLE IF NOT EXISTS agent(
        id INTEGER PRIMARY KEY, account TEXT NOT NULL REFERENCES account,
        name TEXT NOT NULL, instructions TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS agent_settings(agent INTEGER PRIMARY KEY REFERENCES agent ON DELETE CASCADE, archived INTEGER DEFAULT 0);
      CREATE TABLE IF NOT EXISTS agent_revision(id INTEGER PRIMARY KEY, agent INTEGER NOT NULL REFERENCES agent ON DELETE CASCADE,
        name TEXT NOT NULL,instructions TEXT NOT NULL,provider TEXT NOT NULL,model TEXT NOT NULL,created TEXT DEFAULT CURRENT_TIMESTAMP);
      INSERT INTO agent_revision(agent,name,instructions,provider,model)
        SELECT a.id,a.name,a.instructions,a.provider,a.model FROM agent a WHERE NOT EXISTS(SELECT 1 FROM agent_revision r WHERE r.agent=a.id);
      CREATE TABLE IF NOT EXISTS task_agent(
        task INTEGER PRIMARY KEY REFERENCES task, instructions TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS message(
        id INTEGER PRIMARY KEY, task INTEGER NOT NULL REFERENCES task,
        role TEXT NOT NULL, body TEXT NOT NULL, provider TEXT NOT NULL,
        model TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP
      );
    `);
    this.projects = new Projects(this.db);
    this.memory = new (require("./memory").Memory)(this.db);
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
    if (!["Light", "Dark", "System"].includes(theme)) throw new Error("Choose a valid theme.");
    const changed = this.db.prepare(
      "UPDATE account SET name=?,theme=?,instructions=? WHERE id=?"
    ).run(displayName, theme, String(instructions || ""), account);
    if (!changed.changes) throw new Error("Account unavailable.");
  }

  startSession(account) {
    const token = crypto.randomBytes(32).toString("hex");
    const hash = crypto.createHash("sha256").update(token).digest("hex");
    const expires = Date.now() + 7 * 24 * 60 * 60 * 1000;
    this.db.prepare("INSERT OR REPLACE INTO desktop_session VALUES(1,?,?,?)").run(hash, account, expires);
    return token;
  }

  session(token) {
    if (!token) return null;
    const hash = crypto.createHash("sha256").update(token).digest("hex");
    return this.db.prepare("SELECT account, expires FROM desktop_session WHERE token_hash=? AND expires>?")
      .get(hash, Date.now()) || null;
  }

  endSession() {
    this.db.prepare("DELETE FROM desktop_session").run();
  }

  agents(account) {
    return this.db.prepare(`SELECT a.*,COALESCE(m.archived,0) AS archived FROM agent a
      LEFT JOIN agent_settings m ON a.id=m.agent WHERE a.account=? ORDER BY archived,a.name,a.id`).all(account);
  }

  saveAgent({account,id,name,instructions,provider,model}) {
    return this.db.transaction(() => {
      if (!id) id = this.db.prepare("INSERT INTO agent(account,name,instructions,provider,model) VALUES(?,?,?,?,?)")
        .run(account,name,instructions,provider,model).lastInsertRowid;
      else {
        const update = this.db.prepare("UPDATE agent SET name=?,instructions=?,provider=?,model=? WHERE account=? AND id=?")
          .run(name,instructions,provider,model,account,id);
        if (!update.changes) throw new Error("Agent unavailable.");
      }
      this.db.prepare("INSERT INTO agent_revision(agent,name,instructions,provider,model) VALUES(?,?,?,?,?)")
        .run(id,name,instructions,provider,model);
      return id;
    })();
  }

  pruneHistory(account,days) {
    if (![0,30,90,365].includes(days)) throw new Error("Invalid retention period.");
    const filter = days ? "AND updated < datetime('now',?)" : "";
    const cutoff = days ? ["-"+days+" days"] : [];
    return this.db.transaction(() => {
      const tasks = this.db.prepare(`SELECT t.id FROM task t WHERE t.account=? ${filter}
        AND NOT EXISTS(SELECT 1 FROM chat_run WHERE task=t.id AND status='Running')
        AND NOT EXISTS(SELECT 1 FROM assessment WHERE task=t.id AND status IN ('Running','Queued','Waiting for approval'))
        AND NOT EXISTS(SELECT 1 FROM edit_proposal WHERE task=t.id AND status IN ('Running','Queued','Waiting for approval'))`).all(account,...cutoff);
      for (const {id} of tasks) {
        for (const table of ["edit_proposal","assessment","chat_run","task_agent","message"]) this.db.prepare(`DELETE FROM ${table} WHERE task=?`).run(id);
        this.db.prepare("DELETE FROM task WHERE account=? AND id=?").run(account,id);
      }
      return tasks.length;
    })();
  }

  recent(account) {
    return this.db.prepare(
      "SELECT t.id,t.title,t.updated,pt.project FROM task t LEFT JOIN project_task pt ON pt.task=t.id WHERE t.account=? ORDER BY t.updated DESC,t.id DESC"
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

const scopes = Object.freeze({personal:null, project:"project", agent:"agent", task:"task"});

class Memory {
  constructor(db) {
    this.db = db;
    db.exec(`
      CREATE TABLE IF NOT EXISTS memory_note(
        id INTEGER PRIMARY KEY,account TEXT NOT NULL REFERENCES account,scope TEXT NOT NULL,
        project INTEGER REFERENCES project ON DELETE CASCADE,agent INTEGER REFERENCES agent ON DELETE CASCADE,
        task INTEGER REFERENCES task ON DELETE CASCADE,title TEXT NOT NULL,body TEXT NOT NULL,
        pinned INTEGER NOT NULL,expires INTEGER,source TEXT NOT NULL,updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
      CREATE INDEX IF NOT EXISTS memory_owner ON memory_note(account,scope,project,agent,task);
      CREATE TABLE IF NOT EXISTS task_assignee(task INTEGER PRIMARY KEY REFERENCES task ON DELETE CASCADE,
        agent INTEGER REFERENCES agent ON DELETE SET NULL);
      CREATE TABLE IF NOT EXISTS request_context(run INTEGER PRIMARY KEY REFERENCES chat_run ON DELETE CASCADE,
        instructions TEXT NOT NULL,message_ids TEXT NOT NULL,sources TEXT NOT NULL DEFAULT '[]');
    `);
    if (!db.pragma("table_info(request_context)").some(column => column.name === "sources")) {
      db.exec("ALTER TABLE request_context ADD COLUMN sources TEXT NOT NULL DEFAULT '[]'");
    }
  }

  save(account,data) {
    if (!Object.hasOwn(scopes,data.scope)) throw new Error("Choose a memory scope.");
    const table = scopes[data.scope];
    if (table && !this.db.prepare(`SELECT id FROM ${table} WHERE id=? AND account=?`).get(data.target,account)) throw new Error("Memory scope unavailable.");
    const title = String(data.title || "").trim(), body = String(data.body || "").trim();
    if (!title || title.length > 120 || !body || body.length > 4000) throw new Error("Enter a title and up to 4,000 characters of memory.");
    const expires = data.expires == null ? null : Number(data.expires);
    if (expires !== null && (!Number.isSafeInteger(expires) || expires <= Date.now())) throw new Error("Choose a future expiry date.");
    const targets = ["project","agent","task"].map(scope => data.scope === scope ? data.target : null);
    const source = data.sourceTask ? "Reviewed suggestion from task " + data.sourceTask : "User entry";
    if (data.sourceTask && !this.db.prepare("SELECT id FROM task WHERE account=? AND id=?").get(account,data.sourceTask)) throw new Error("Source task unavailable.");
    const other = this.db.prepare(`SELECT id FROM memory_note WHERE account=? AND scope=? AND project IS ? AND agent IS ? AND task IS ?
      AND title=? COLLATE NOCASE AND id<>?`).get(account,data.scope,...targets,title,data.id || 0);
    if (other) throw new Error("A note with this title already exists here. Edit the existing note to resolve the conflict.");
    if (data.id) {
      const changed = this.db.prepare(`UPDATE memory_note SET title=?,body=?,pinned=?,expires=?,updated=CURRENT_TIMESTAMP
        WHERE account=? AND id=? AND scope=? AND project IS ? AND agent IS ? AND task IS ?`).run(title,body,+Boolean(data.pinned),expires,account,data.id,data.scope,...targets);
      if (!changed.changes) throw new Error("Note unavailable.");
    } else {
      this.db.prepare("INSERT INTO memory_note(account,scope,project,agent,task,title,body,pinned,expires,source) VALUES(?,?,?,?,?,?,?,?,?,?)")
        .run(account,data.scope,...targets,title,body,+Boolean(data.pinned),expires,source);
    }
  }

  selectDetailed(account,task,query) {
    const owner = this.db.prepare(`SELECT t.id,pt.project,ta.agent FROM task t LEFT JOIN project_task pt ON pt.task=t.id
      LEFT JOIN task_assignee ta ON ta.task=t.id WHERE t.id=? AND t.account=?`).get(task,account);
    if (!owner) throw new Error("Task unavailable.");
    const words = new Set(query.toLowerCase().match(/[\p{L}\p{N}]{3,}/gu) || []);
    const rows = this.db.prepare(`SELECT id,title,body,pinned,scope,project,agent,task,source FROM memory_note WHERE account=? AND (expires IS NULL OR expires>?)
      AND (scope='personal' OR project=? OR agent=? OR task=?) ORDER BY pinned DESC,updated DESC,id DESC`)
      .all(account,Date.now(),owner.project,owner.agent,task);
    const scored = rows.map(row => {
      const tokens = new Set((row.title+" "+row.body).toLowerCase().match(/[\p{L}\p{N}]{3,}/gu));
      let score = row.pinned ? 100000 : 0;
      for (const word of words) if (tokens.has(word)) score++;
      return {row,score};
    }).filter(item=>item.score).sort((a,b)=>b.score-a.score);
    const selected = [];
    let size = 0;
    for (const {row} of scored) {
      const content = row.title + "\n" + row.body;
      if (size + content.length > 8000) continue;
      selected.push({
        kind:"memory",
        label:row.title,
        scope:row.scope,
        target:row[row.scope] || null,
        source:row.source,
        content
      });
      size += content.length;
    }
    return selected;
  }

  select(account,task,query) {
    return this.selectDetailed(account,task,query).map(note=>note.content).join("\n\n");
  }
}
module.exports = { Memory };

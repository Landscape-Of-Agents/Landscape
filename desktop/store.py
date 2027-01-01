"""Account-scoped, transactional local history."""
import hashlib
import hmac
import secrets
import sqlite3


class Store:
    def __init__(self, path):
        self.db = sqlite3.connect(path)
        self.db.row_factory = sqlite3.Row
        self.db.executescript("""
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS account(
                id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT DEFAULT '',
                salt BLOB, digest BLOB, theme TEXT DEFAULT 'Light', instructions TEXT DEFAULT '');
            CREATE TABLE IF NOT EXISTS task(
                id INTEGER PRIMARY KEY, account TEXT NOT NULL REFERENCES account,
                title TEXT NOT NULL, updated TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
            CREATE TABLE IF NOT EXISTS message(
                id INTEGER PRIMARY KEY, task INTEGER NOT NULL REFERENCES task,
                role TEXT NOT NULL, body TEXT NOT NULL, provider TEXT NOT NULL,
                model TEXT NOT NULL, created TEXT DEFAULT CURRENT_TIMESTAMP);
        """)

    def password(self, name, password, register=False):
        name = name.strip()
        identity = "local:" + name.casefold()
        if register:
            if not name or len(password) < 12:
                raise ValueError("Enter a name and a password of at least 12 characters.")
            salt = secrets.token_bytes(16)
            digest = self.derive(password, salt)
            try:
                with self.db:
                    self.db.execute("INSERT INTO account(id,name,salt,digest) VALUES(?,?,?,?)",
                                    (identity, name, salt, digest))
            except sqlite3.IntegrityError:
                raise ValueError("An account already uses this name.") from None
        else:
            account = self.profile(identity)
            if not account or not hmac.compare_digest(self.derive(password, account["salt"]), account["digest"]):
                raise ValueError("Check your name and password.")
        return identity

    @staticmethod
    def derive(password, salt):
        return hashlib.scrypt(password.encode(), salt=salt, n=2**15, r=8, p=2, maxmem=64*1024**2)

    def google(self, info):
        identity = "google:" + info["sub"]
        with self.db:
            self.db.execute("""INSERT INTO account(id,name,email) VALUES(?,?,?)
                ON CONFLICT(id) DO UPDATE SET email=excluded.email""",
                (identity, info.get("name") or info["email"], info["email"]))
        return identity

    def profile(self, account):
        return self.db.execute("SELECT * FROM account WHERE id=?", (account,)).fetchone()

    def update(self, account, name, theme, instructions):
        if not name.strip():
            raise ValueError("Enter a display name.")
        with self.db:
            self.db.execute("UPDATE account SET name=?,theme=?,instructions=? WHERE id=?",
                            (name.strip(), theme, instructions, account))

    def recent(self, account):
        return self.db.execute("SELECT * FROM task WHERE account=? ORDER BY updated DESC,id DESC", (account,))

    def messages(self, account, task):
        return self.db.execute("""SELECT m.* FROM message m JOIN task t ON m.task=t.id
            WHERE t.account=? AND t.id=? ORDER BY m.id""", (account, task)).fetchall()

    def append(self, account, task, role, body, provider, model):
        with self.db:
            if task is None:
                task = self.db.execute("INSERT INTO task(account,title) VALUES(?,?)",
                                       (account, " ".join(body.split())[:70])).lastrowid
            if not self.db.execute("UPDATE task SET updated=CURRENT_TIMESTAMP WHERE account=? AND id=?",
                                   (account, task)).rowcount:
                raise ValueError("Task unavailable.")
            self.db.execute("INSERT INTO message(task,role,body,provider,model) VALUES(?,?,?,?,?)",
                            (task, role, body, provider, model))
        return task


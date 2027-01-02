class Teams {
  constructor(db) {
    this.db=db;
    db.exec(`
      CREATE TABLE IF NOT EXISTS local_team(id INTEGER PRIMARY KEY,name TEXT NOT NULL,owner TEXT NOT NULL REFERENCES account);
      CREATE TABLE IF NOT EXISTS team_member(team INTEGER NOT NULL REFERENCES local_team ON DELETE CASCADE,
        account TEXT NOT NULL REFERENCES account,role TEXT NOT NULL CHECK(role IN('Owner','Admin','Member')),
        accepted INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(team,account));
      CREATE TABLE IF NOT EXISTS team_template(id INTEGER PRIMARY KEY,team INTEGER NOT NULL REFERENCES local_team ON DELETE CASCADE,
        name TEXT NOT NULL,instructions TEXT NOT NULL,provider TEXT NOT NULL,model TEXT NOT NULL,
        author TEXT NOT NULL REFERENCES account,created TEXT DEFAULT CURRENT_TIMESTAMP);
    `);
  }
  list(account) {
    return this.db.prepare("SELECT t.id,t.name,m.role,m.accepted FROM local_team t JOIN team_member m ON m.team=t.id WHERE m.account=? ORDER BY t.name").all(account);
  }
  member(account,team) {
    const m=this.db.prepare("SELECT role FROM team_member WHERE team=? AND account=? AND accepted=1").get(team,account);
    if(!m)throw new Error("Join this team to access its shared workspace.");
    return m.role;
  }
  create(account,name) {
    name=String(name||"").trim();
    if(!name||name.length>100)throw new Error("Enter a team name of up to 100 characters.");
    return this.db.transaction(()=>{
      const id=this.db.prepare("INSERT INTO local_team(name,owner) VALUES(?,?)").run(name,account).lastInsertRowid;
      this.db.prepare("INSERT INTO team_member VALUES(?,?,'Owner',1)").run(id,account);
      return id;
    })();
  }
  invite(account,team,identity) {
    if(this.member(account,team)==="Member")throw new Error("Only team administrators can invite people.");
    const rows=this.db.prepare("SELECT id FROM account WHERE (email<>'' AND email=? COLLATE NOCASE) OR id=?").all(identity,"local:"+String(identity).trim().toLocaleLowerCase("en-US"));
    if(rows.length!==1)throw new Error("Enter the verified email or local sign-in name of an existing account on this device.");
    this.db.prepare("INSERT OR IGNORE INTO team_member(team,account,role) VALUES(?,?,'Member')").run(team,rows[0].id);
  }
  membership(account,team,target,change) {
    if(change==="accept"){
      if(!this.db.prepare("UPDATE team_member SET accepted=1 WHERE team=? AND account=? AND accepted=0").run(team,account).changes)throw new Error("Invitation unavailable.");
      return;
    }
    if(change==="leave"){
      if(!this.db.prepare("DELETE FROM team_member WHERE team=? AND account=? AND role<>'Owner'").run(team,account).changes)throw new Error("The owner must retain membership.");
      return;
    }
    if(this.member(account,team)!=="Owner" || target===account || !["Member","Admin","remove"].includes(change))throw new Error("Only the owner can manage other members.");
    if(change==="remove")this.db.prepare("DELETE FROM team_member WHERE team=? AND account=? AND role<>'Owner'").run(team,target);
    else this.db.prepare("UPDATE team_member SET role=? WHERE team=? AND account=? AND role<>'Owner' AND accepted=1").run(change,team,target);
  }
  details(account,team) {
    const role=this.member(account,team);
    return {role,members:this.db.prepare("SELECT a.id,a.name,m.role,m.accepted FROM team_member m JOIN account a ON a.id=m.account WHERE m.team=? ORDER BY a.name").all(team),
      templates:this.db.prepare("SELECT id,name,instructions,provider,model,created FROM team_template WHERE team=? ORDER BY id DESC").all(team)};
  }
  share(account,team,id) {
    this.member(account,team);
    const agent=this.db.prepare("SELECT * FROM agent WHERE id=? AND account=?").get(id,account);
    if(!agent)throw new Error("Agent unavailable.");
    this.db.prepare("INSERT INTO team_template(team,name,instructions,provider,model,author) VALUES(?,?,?,?,?,?)").run(team,agent.name,agent.instructions,agent.provider,agent.model,account);
  }
}
module.exports={Teams};

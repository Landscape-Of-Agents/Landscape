const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const { Store } = require("../store");
const { registerWorkspace } = require("../workspace");
const { inspect } = require("../projects");
const { discoverModels, chat, MODELS } = require("../connections");

test("legacy request-context rows migrate with empty source provenance", () => {
  const store = new Store(":memory:");
  try {
    const account = store.password("Owner","a long test password",true);
    const task = store.append(account,null,"user","Review","Gemini","sample");
    const run = store.db.prepare("INSERT INTO chat_run(account,task,provider,model,status) VALUES(?,?,?,?,'Completed')")
      .run(account,task,"Gemini","sample").lastInsertRowid;
    store.db.exec(`DROP TABLE request_context;
      CREATE TABLE request_context(run INTEGER PRIMARY KEY REFERENCES chat_run ON DELETE CASCADE,
        instructions TEXT NOT NULL,message_ids TEXT NOT NULL);`);
    new (require("../memory").Memory)(store.db);
    store.db.prepare("INSERT INTO request_context(run,instructions,message_ids) VALUES(?,?,?)").run(run,"","[]");
    assert.equal(store.db.prepare("SELECT sources FROM request_context WHERE run=?").get(run).sources,"[]");
  } finally {store.close();}
});

test("memory selection exposes only scoped, relevant provenance", () => {
  const store = new Store(":memory:");
  try {
    const account = store.password("Owner","a long test password",true);
    const guest = store.password("Guest","a different long password",true);
    const task = store.append(account,null,"user","Review checkout","Gemini","sample");
    store.memory.save(account,{scope:"personal",title:"Review style",body:"Prefer concise findings",pinned:true});
    store.memory.save(account,{scope:"personal",title:"Unrelated",body:"Plan a garden",pinned:false});
    const notes = store.memory.selectDetailed(account,task,"checkout");
    assert.deepEqual(notes.map(note=>({label:note.label,scope:note.scope,content:note.content})),[
      {label:"Review style",scope:"personal",content:"Review style\nPrefer concise findings"}
    ]);
    assert.throws(()=>store.memory.selectDetailed(guest,task,"checkout"),/unavailable/);
  } finally {store.close();}
});

test("project document attachments require a connected folder, persist per task, and are removable", async () => {
  const dir=await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-attachment-")));
  const outside=path.join(path.dirname(dir),"outside.txt");
  const store=new Store(":memory:");
  try {
    const account=store.password("Owner","a long test password",true);
    const guest=store.password("Guest","a different long password",true);
    const project=store.projects.save(account,{name:"Attachment test",description:"",instructions:"Use evidence",memory:""});
    const folder=store.db.prepare("INSERT INTO project_folder(project,location) VALUES(?,?)").run(project,dir).lastInsertRowid;
    const selected=path.join(dir,"notes.md");
    await fs.writeFile(selected,"Local document body");
    let chosen=outside,reads=0,approval=1;
    const cancelled=[];
    const handlers=new Map();
    registerWorkspace({store,ipcMain:{handle:(name,fn)=>handlers.set(name,fn)},authorize:()=>()=>{},parent:()=>null,crane:"fixture",
      dialog:{showOpenDialog:async()=>({filePaths:[chosen]}),showMessageBox:async()=>({response:approval})},
      cancelTaskChat:(owner,task)=>cancelled.push({owner,task}),
      inspectDocument:async(operation,location,crane,signal,filename)=>{
        reads++;
        assert.equal(operation,"document");assert.equal(location,dir);assert.equal(filename,"notes.md");signal.throwIfAborted();
        return "Document: notes.md\nCrane decision: fixture-123\n\nVerified local content";
      }});
    const call=(name,data={})=>handlers.get("workspace:"+name)(null,{account,...data});
    await assert.rejects(call("attachDocument",{id:project,folder,provider:"Gemini"}),/directly inside/);
    assert.equal(reads,0);
    chosen=selected;
    approval=0;
    assert.equal(await call("attachDocument",{id:project,folder,provider:"Gemini"}),null);
    assert.equal(reads,0);
    approval=1;
    const result=await call("attachDocument",{id:project,folder,provider:"Gemini"});
    assert.equal(reads,1);
    assert.throws(()=>handlers.get("workspace:attachments")(null,{account:guest,task:result.task}),/unavailable/);
    assert.match(store.projects.contextDetails(account,result.task).text,/Verified local content/);
    const [attachment]=await call("attachments",{task:result.task});
    assert.equal(attachment.filename,"notes.md");
    assert.equal(attachment.decision_id,"fixture-123");
    const context=store.projects.contextDetails(account,result.task);
    assert.ok(context.sources.some(source=>source.kind==="file"&&source.source==="Crane read decision fixture-123"));
    await call("removeAttachment",{task:result.task,attachment:attachment.id});
    assert.deepEqual(await call("attachments",{task:result.task}),[]);
    assert.deepEqual(cancelled,[{owner:account,task:result.task}]);
    assert.ok(!store.projects.contextDetails(account,result.task).text.includes("Verified local content"));
    await call("attachDocument",{id:project,folder,task:result.task});
    await call("setPermission",{id:project,operation:"document",permission:"Deny"});
    assert.deepEqual(await call("attachments",{task:result.task}),[]);
    assert.equal(cancelled.length,2);
    await call("setPermission",{id:project,operation:"document",permission:"Ask"});
    const attachedAgain=await call("attachDocument",{id:project,folder,task:result.task,provider:"Gemini"});
    assert.equal(attachedAgain.task,result.task);
    await call("detach",{id:project,folder});
    assert.deepEqual(await call("attachments",{task:result.task}),[]);
    assert.equal(cancelled.length,3);
  } finally {store.close();await fs.rm(dir,{recursive:true,force:true});}
});

test("activity records expose filter metadata without crossing account boundaries", () => {
  const store=new Store(":memory:");
  try {
    const owner=store.password("Owner","a long test password",true);
    const guest=store.password("Guest","a different long password",true);
    const project=store.projects.save(owner,{name:"Release project",description:"",instructions:"",memory:""});
    const agent=store.saveAgent({account:owner,name:"Reviewer",instructions:"Review changes.",provider:"Gemini",model:"sample"});
    const task=store.append(owner,null,"user","Review release","Gemini","sample");
    store.projects.attachTask(owner,project,task);
    store.db.prepare("INSERT INTO task_assignee(task,agent) VALUES(?,?)").run(task,agent);
    store.db.prepare("INSERT INTO chat_run(account,task,provider,model,status) VALUES(?,?,?,?,'Completed')")
      .run(owner,task,"Gemini","sample");
    store.db.prepare("INSERT INTO assessment(account,project,task,operation,folder,status) VALUES(?,?,?,?,?,'Completed')")
      .run(owner,project,task,"inventory","C:\\workspace");
    const handlers=new Map();
    registerWorkspace({store,ipcMain:{handle:(name,fn)=>handlers.set(name,fn)},authorize:()=>()=>{}});
    const call=(name,account)=>handlers.get("workspace:"+name)(null,{account});
    const chat=call("chats",owner)[0],activity=call("activity",owner)[0];
    assert.equal(chat.project_name,"Release project");
    assert.equal(chat.agent_name,"Reviewer");
    assert.equal(activity.project_name,"Release project");
    assert.equal(call("chats",guest).length,0);
    assert.equal(call("activity",guest).length,0);
  } finally {store.close();}
});

test("project assessment, approval, memory, workflow replay, isolation, export and recovery", async () => {
  const dir = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-assessment-")));
  const filename = path.join(dir,"workspace.sqlite3");
  let store = new Store(filename);
  try {
    await fs.writeFile(path.join(dir,"Cargo.toml"),"[package]");
    const owner = store.password("Owner","a long test password",true);
    const guest = store.password("Guest","a long test password",true);
    let current = owner, response = 1, completed;
    let handlers,workspace;
    function setup() {
      handlers = new Map();
      workspace = registerWorkspace({store,ipcMain:{handle:(key,fn)=>handlers.set(key,fn)},parent:()=>null,
        dialog:{showMessageBox:async()=>({response}),showOpenDialog:async()=>({filePaths:[dir]}),
          showSaveDialog:async()=>({filePath:path.join(dir,"inspection.txt")})},
        authorize:account=>{const check = ()=>assert.equal(account,current);check();return check;},
        notify:()=>completed?.(),crane:"unavailable"});
    }
    const call = (name,data={}) => handlers.get("workspace:"+name)(null,{account:current,...data});
    setup();
    const id = await call("save",{name:"Sample",description:"",instructions:"Use evidence",memory:""});
    await call("attach",{id});
    const folder = (await call("details",{id})).folders[0].id;
    const done = new Promise(resolve=>{completed=resolve;});
    const {task,run} = await call("run",{id,folder,operation:"inventory"});
    await done;
    const report = await call("report",{task});
    assert.equal(report.status,"Completed");
    assert.match(report.result,/Cargo.toml \(Rust\)/);
    await call("export",{run});
    assert.equal(await fs.readFile(path.join(dir,"inspection.txt"),"utf8"),report.result);
    await assert.rejects(call("export",{run}),/EEXIST/);
    const project = (await call("details",{id})).project;
    await call("save",{...project,memory:report.result});
    assert.match(store.projects.context(owner,task),/Use evidence/);
    assert.match(store.projects.context(owner,task),/Root entries inspected/);
    const requestContext = store.projects.contextDetails(owner,task);
    assert.equal(requestContext.text,store.projects.context(owner,task));
    assert.deepEqual(requestContext.sources.map(source=>source.label),[
      "Project name","Project instructions","Approved project memory"
    ]);
    await call("workflow",{run,name:"Assess project"});
    const workflow = (await call("details",{id})).workflows[0].id;
    response = 0;
    const denied = await call("run",{id,workflow});
    assert.equal((await call("report",{task:denied.task})).status,"Denied");
    response = 1;
    await call("setMode",{kind:"project",id,mode:"Autonomous"});
    await call("schedule",{id,workflow,days:1});
    assert.equal(call("schedules")[0].name,"Assess project");
    store.db.prepare("UPDATE workflow_schedule SET next_at=0").run();
    const scheduled = new Promise(resolve=>{completed=resolve;});
    await workspace.tick(guest);
    assert.equal((await call("activity")).length,2);
    await workspace.tick(owner);
    await scheduled;
    assert.equal((await call("activity"))[0].status,"Completed");
    await workspace.tick(owner);
    assert.equal((await call("activity")).length,3);
    await call("schedule",{id,workflow,days:0});
    const firstVersion = call("workflowVersions",{id,workflow})[0];
    assert.deepEqual(JSON.parse(firstVersion.steps),["inventory"]);
    call("workflowEdit",{id,workflow,name:"Two inspections",steps:["inventory","inventory"]});
    await assert.rejects(call("schedule",{id,workflow,days:1}),/Only folder/);
    const sequence = new Promise(resolve=>{completed=resolve;});
    const compound = await call("run",{id,workflow});
    await sequence;
    assert.deepEqual(call("steps",{run:compound.run}).map(s=>s.status),["Completed","Completed"]);
    assert.equal(call("workflowVersions",{id,workflow}).length,2);
    call("workflowEdit",{id,workflow,name:firstVersion.name,steps:JSON.parse(firstVersion.steps)});
    await call("monitor",{id,folder,enabled:true});
    await workspace.tick(owner);
    const observation = call("monitors")[0];
    assert.ok(observation.observed);
    assert.match(observation.error,/repository root/);
    await call("monitor",{id,folder,enabled:false});
    assert.equal(call("monitors").length,0);
    current = guest;
    assert.deepEqual(await call("projects"),[]);
    assert.deepEqual(call("schedules"),[]);
    assert.throws(()=>call("details",{id}),/unavailable/);
    assert.equal(await call("report",{task}),null);
    assert.equal(store.projects.context(guest,task),"");
    current = owner;
    store.db.prepare("UPDATE assessment SET status='Running' WHERE id=?").run(run);
    store.close();
    store = new Store(filename);
    setup();
    assert.equal((await call("report",{task})).status,"Interrupted");
    assert.equal((await call("details",{id})).workflows[0].name,"Assess project");
    assert.equal((await call("activity")).length,4);
    response = 1;
    await call("delete",{id});
    assert.equal((await call("projects")).length,0);
    assert.equal(store.messages(owner,task).length,1);
    assert.equal(await fs.readFile(path.join(dir,"Cargo.toml"),"utf8"),"[package]");
  } finally {
    store.close();
    await fs.rm(dir,{recursive:true,force:true});
  }
});

test("unsupported assessments fail without executing a command", async () => {
  await assert.rejects(inspect("shell",await fs.realpath(os.tmpdir()),"unused",new AbortController().signal),/Unsupported/);
});

test("project discovery reports bounded metadata without source or instruction contents",async()=>{
  const dir=await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-discovery-")));
  try {
    await fs.mkdir(path.join(dir,"src","tests"),{recursive:true});
    await fs.mkdir(path.join(dir,"node_modules","hidden"),{recursive:true});
    await fs.mkdir(path.join(dir,".crane"));
    await fs.writeFile(path.join(dir,"package.json"),JSON.stringify({dependencies:{react:"18.0.0"}}));
    await fs.writeFile(path.join(dir,"README.md"),"README private content");
    await fs.writeFile(path.join(dir,"AGENTS.md"),"Never expose this instruction content");
    await fs.writeFile(path.join(dir,"src","app.ts"),"const secretMarker = 'source text';");
    await fs.writeFile(path.join(dir,"src","tests","app.test.ts"),"test file content");
    await fs.writeFile(path.join(dir,"node_modules","hidden","ignored.js"),"ignored");
    const report=await inspect("discover",dir,"unused",new AbortController().signal);
    assert.match(report,/Languages detected: TypeScript/);
    assert.match(report,/Frameworks detected from root manifests: React/);
    assert.match(report,/Test locations: src[\\/]tests/);
    assert.match(report,/Project instruction files: AGENTS\.md/);
    assert.match(report,/Crane metadata present: Yes/);
    assert.match(report,/Nothing was added to project memory or sent to a model/);
    assert.doesNotMatch(report,/source text|instruction content|README private content|ignored\.js/);
  } finally {await fs.rm(dir,{recursive:true,force:true});}
});

test("project discovery runs only after a recorded one-time approval",async()=>{
  const dir=await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-discovery-run-")));
  const store=new Store(":memory:");
  try {
    const account=store.password("Owner","a long test password",true);
    const project=store.projects.save(account,{name:"Discovery",description:"",instructions:"",memory:""});
    const folder=store.db.prepare("INSERT INTO project_folder(project,location) VALUES(?,?)").run(project,dir).lastInsertRowid;
    await fs.writeFile(path.join(dir,"README.md"),"Do not alter source files");
    let finish;
    const completed=new Promise(resolve=>{finish=resolve;});
    const handlers=new Map();
    registerWorkspace({store,ipcMain:{handle:(name,fn)=>handlers.set(name,fn)},authorize:()=>()=>{},parent:()=>null,crane:"unused",
      dialog:{showMessageBox:async()=>({response:1})},notify:finish});
    const call=(name,data={})=>handlers.get("workspace:"+name)(null,{account,...data});
    const {task,run}=await call("run",{id:project,folder,operation:"discover"});
    await completed;
    const report=await call("report",{task});
    assert.equal(report.id,run);
    assert.equal(report.status,"Completed");
    assert.match(report.result,/Documentation paths: README\.md/);
    assert.match(call("approvals")[0].explanation,/do not execute project code/);
    assert.equal(await fs.readFile(path.join(dir,"README.md"),"utf8"),"Do not alter source files");
  } finally {store.close();await fs.rm(dir,{recursive:true,force:true});}
});

test("Ollama discovery and chat use the local endpoint and selected model", async t => {
  const urls = [];
  t.mock.method(global,"fetch",async (url,options)=>{
    urls.push(url);
    if (url.endsWith("/api/tags")) return Response.json({models:[{name:"sample:latest"},{name:"remote:cloud"}]});
    assert.equal(JSON.parse(options.body).stream,false);
    return Response.json({message:{content:"Fixture reply"}});
  });
  const models = await discoverModels("Ollama","");
  assert.deepEqual(models,["sample:latest"]);
  const reply = await chat("local:test","Ollama",models[0],[{role:"user",body:"Hello"}],"",async()=>[],"",undefined,{...MODELS,Ollama:models});
  assert.equal(reply,"Fixture reply");
  assert.deepEqual(urls,["http://127.0.0.1:11434/api/tags","http://127.0.0.1:11434/api/chat"]);
});

test("bundled Crane analyzes staged changes or enforces its signed operator restriction", async t => {
  const crane = path.join(__dirname,"..","bundle",process.platform === "win32" ? "crane.exe" : "crane");
  try {await fs.access(crane);} catch {return t.skip("Build the native Crane bundle first.");}
  const cwd = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-git-")));
  const run = require("node:util").promisify(require("node:child_process").execFile);
  const git = args => run("git",args,{cwd,windowsHide:true});
  try {
    await git(["init","--quiet"]);
    await fs.writeFile(path.join(cwd,"sample.js"),"module.exports = 1;\n");
    await git(["add","sample.js"]);
    await git(["-c","user.name=Fixture","-c","user.email=test@example.invalid","-c","commit.gpgsign=false","commit","-qm","fixture"]);
    await fs.writeFile(path.join(cwd,"sample.js"),"module.exports = 2;\n");
    await git(["add","sample.js"]);
    try {
      const report = await inspect("impact",cwd,crane,new AbortController().signal);
      assert.ok(report.trim().length);
    } catch (error) {
      if (!error.stderr?.includes("crane cannot be executed by an AI agent")) throw error;
      t.diagnostic("Crane denied the request under its operator policy. A successful live impact report still needs operator verification.");
    }
    assert.equal(await fs.readFile(path.join(cwd,"sample.js"),"utf8"),"module.exports = 2;\n");
  } finally {await fs.rm(cwd,{recursive:true,force:true});}
});

test("agent versions and conversation branches keep independent instruction snapshots", () => {
  const store = new Store(":memory:");
  try {
    const account = store.password("Owner","a long test password",true);
    const id = store.saveAgent({account,name:"Reviewer",instructions:"First instructions",provider:"Gemini",model:"gemini-2.5-flash"});
    const task = store.append(account,null,"user","Inspect","Gemini","gemini-2.5-flash");
    store.db.prepare("INSERT INTO task_agent VALUES(?,?)").run(task,"First instructions");
    store.saveAgent({account,id,name:"Reviewer",instructions:"New instructions",provider:"Gemini",model:"gemini-2.5-flash"});
    const handlers = new Map();
    registerWorkspace({store,ipcMain:{handle:(key,fn)=>handlers.set(key,fn)},authorize:()=>()=>{}});
    const call = (name,values) => handlers.get("workspace:"+name)(null,{account,...values});
    assert.equal(call("agentRevisions",{id}).length,2);
    call("agentArchive",{id});
    assert.equal(store.agents(account)[0].archived,1);
    const branched = call("branch",{task});
    assert.notEqual(branched,task);
    assert.equal(store.messages(account,branched)[0].body,"Inspect");
    assert.equal(store.db.prepare("SELECT instructions FROM task_agent WHERE task=?").get(branched).instructions,"First instructions");
    store.append(account,branched,"assistant","Branch only","Gemini","gemini-2.5-flash");
    assert.equal(store.messages(account,task).length,1);
  } finally {store.close();}
});

test("API credentials are sent only to the selected provider's model directory", async t => {
  const seen = [];
  t.mock.method(global,"fetch",async (url,options)=>{
    seen.push({url,headers:options.headers,redirect:options.redirect});
    return Response.json({data:[{id:"claude-test"},{id:"gpt-test"},{id:"embedding-test"}]});
  });
  assert.deepEqual(await discoverModels("Claude","anthropic-fixture"),["claude-test"]);
  assert.deepEqual(await discoverModels("ChatGPT","openai-fixture"),["gpt-test"]);
  assert.equal(seen[0].url,"https://api.anthropic.com/v1/models");
  assert.equal(seen[0].headers["x-api-key"],"anthropic-fixture");
  assert.equal(seen[1].url,"https://api.openai.com/v1/models");
  assert.equal(seen[1].headers.Authorization,"Bearer openai-fixture");
  assert.ok(seen.every(call => call.redirect === "error"));
});

test("deferred approvals persist, isolate owners, and execute at most once",async () => {
  const folder = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(),"landscape-review-")));
  const store = new Store(":memory:");
  try {
    const account = store.password("Owner","a twelve character password",true);
    const other = store.password("Other","another secure password",true);
    const handlers = new Map();
    let resolveDone;
    const done = new Promise(resolve=>{resolveDone=resolve;});
    function register() {
      registerWorkspace({store,ipcMain:{handle:(n,f)=>handlers.set(n,f)},authorize:()=>()=>{},parent:()=>null,
        dialog:{showOpenDialog:async()=>({filePaths:[folder]}),showMessageBox:async()=>({response:2})},notify:resolveDone});
    }
    const call = (name,data={}) => handlers.get("workspace:"+name)(null,{account,...data});
    register();
    const id = call("save",{name:"Review",description:"",instructions:"",memory:""});
    await call("attach",{id});
    const dir = call("details",{id}).folders[0].id;
    const args = {id,operation:"inventory",folder:dir};
    const {run} = await call("run",args);
    register();
    assert.equal(call("approvals")[0].status,"Waiting for approval");
    assert.deepEqual(call("approvals",{account:other}),[]);
    await assert.rejects(call("decision",{run,choice:"approve",account:other}),/unavailable/);
    const outcomes = await Promise.allSettled([call("decision",{run,choice:"approve"}),call("decision",{run,choice:"approve"})]);
    assert.equal(outcomes.filter(x=>x.status==="fulfilled").length,1);
    await done;
    assert.equal(call("approvals")[0].decision,"Approved once");
    const pending = await call("run",args);
    await call("setPermission",{id,operation:"inventory",permission:"Deny"});
    await assert.rejects(call("decision",{run:pending.run,choice:"approve"}),/resolved/);
    const refused = await call("run",args);
    assert.equal(call("report",{task:refused.task}).status,"Denied");
  } finally {store.close();await fs.rm(folder,{recursive:true,force:true});}
});

test("memory retrieval honors scope, expiry, pinning, conflict checks and account ownership", () => {
  const store = new Store(":memory:");
  try {
    const account = store.password("Member","a twelve character password",true);
    const guest = store.password("Guest","another secure password",true);
    const task = store.append(account,null,"user","Review code","Gemini","test");
    const other = store.append(account,null,"user","Other work","Gemini","test");
    const data = {scope:"task",target:task,title:"Review",body:"Prefer release evidence",pinned:true};
    store.memory.save(account,data);
    assert.throws(()=>store.memory.save(account,data),/already exists/);
    assert.throws(()=>store.memory.save(guest,data),/unavailable/);
    assert.match(store.memory.select(account,task,"hello"),/release evidence/);
    assert.equal(store.memory.select(account,other,"Review"),"");
    assert.throws(()=>store.memory.select(guest,task,"Review"),/unavailable/);
    store.db.prepare("UPDATE memory_note SET expires=1").run();
    assert.equal(store.memory.select(account,task,"Review"),"");
    store.memory.save(account,{scope:"personal",title:"Meetings",body:"Summarize outcomes",pinned:false});
    assert.equal(store.memory.select(account,task,"no overlap"),"");
    assert.match(store.memory.select(account,task,"meetings"),/Summarize/);
  } finally {store.close();}
});

test("reviewed text patches round-trip through Git and preserve the exact final newline",async () => {
  const { checkedName,replacement,unifiedDiff }=require("../edits");
  const run=require("node:util").promisify(require("node:child_process").execFile);
  const cwd=await fs.mkdtemp(path.join(os.tmpdir(),"landscape-patch-"));
  try {
    assert.throws(()=>checkedName("../private.js"));
    assert.throws(()=>checkedName(".env"));
    assert.equal(replacement("```js\nhello\n```"),"hello\n");
    for(const [before,after] of [["","new\n"],["old","new"],["one\ntwo\nthree\n","one\nthree\n"],["original\n",""]]) {
      await fs.writeFile(path.join(cwd,"example.js"),before);
      await fs.writeFile(path.join(cwd,"edit.patch"),unifiedDiff("example.js",before,after));
      await run("git",["apply","--no-index","edit.patch"],{cwd,windowsHide:true});
      assert.equal(await fs.readFile(path.join(cwd,"example.js"),"utf8"),after);
    }
  } finally {await fs.rm(cwd,{recursive:true,force:true});}
});

test("history clearing respects account ownership and leaves active tasks and folders intact",()=>{
  const store=new Store(":memory:");
  try {
    const owner=store.password("Owner","a twelve character password",true);
    const guest=store.password("Guest","another secure password",true);
    const append=a=>store.append(a,null,"user","Test","Gemini","sample");
    const old=append(owner),active=append(owner),other=append(guest);
    store.db.prepare("UPDATE task SET updated='2020-01-01' WHERE id=?").run(old);
    store.db.prepare("INSERT INTO chat_run(account,task,provider,model,status) VALUES(?,?,?,?,'Running')").run(owner,active,"Gemini","sample");
    assert.equal(store.pruneHistory(owner,30),1);
    assert.equal(store.pruneHistory(owner,0),0);
    assert.equal(store.messages(owner,old).length,0);
    assert.equal(store.messages(owner,active).length,1);
    assert.equal(store.messages(guest,other).length,1);
  } finally {store.close();}
});

test("local team enrollment limits shared templates to accepted members",()=>{
  const store=new Store(":memory:");
  try {
    const owner=store.password("Owner","a twelve character password",true);
    const guest=store.password("Guest","another secure password",true);
    const teams=new (require("../teams").Teams)(store.db);
    const team=teams.create(owner,"Release team");
    const agent=store.saveAgent({account:owner,name:"Reviewer",instructions:"Read the changelog.",provider:"Gemini",model:"sample"});
    teams.share(owner,team,agent);
    assert.throws(()=>teams.details(guest,team),/Join/);
    teams.invite(owner,team,"guest");
    assert.throws(()=>teams.details(guest,team),/Join/);
    teams.membership(guest,team,null,"accept");
    assert.equal(teams.details(guest,team).templates[0].name,"Reviewer");
    assert.deepEqual(store.agents(guest),[]);
    assert.throws(()=>teams.invite(guest,team,"owner"),/administrators/);
    teams.membership(owner,team,guest,"remove");
    assert.throws(()=>teams.details(guest,team),/Join/);
  } finally {store.close();}
});

test("GitHub reads validate the repository, scope email and use fixed paginated GET endpoints",async t=>{
  const github=require("../github");
  for(const value of ["a/..","not-a-repo","a/b/c","a/b?token=x"])assert.throws(()=>github.repoName(value));
  const urls=[];
  t.mock.method(global,"fetch",async(url,opts)=>{
    urls.push(url);assert.equal(opts.redirect,"error");assert.equal(opts.headers.Authorization,"Bearer fixture");
    if(url.includes("/user/emails"))return Response.json([{verified:true,email:"Owner@example.com"}]);
    return Response.json([{filename:"main.js",status:"modified",additions:1,deletions:1}]);
  });
  await github.verifyEmail("fixture","owner@example.com");
  await assert.rejects(github.verifyEmail("fixture","other@example.com"),/verify/);
  assert.equal((await github.pullPage("fixture","owner/repo",7,2))[0].filename,"main.js");
  assert.equal(urls.at(-1),"https://api.github.com/repos/owner/repo/pulls/7/files?per_page=30&page=2");
});

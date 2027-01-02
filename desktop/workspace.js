const fs = require("node:fs/promises");
const path = require("node:path");
const { operations, inspect } = require("./projects");

function registerWorkspace({ ipcMain, dialog, parent, store, authorize, crane, notify, cancelTaskChat = () => {}, inspectDocument = inspect }) {
  const projects = store.projects;
  const db = store.db;
  const teams=new (require("./teams").Teams)(db);
  const active = new Map();
  const queue = new Map();
  const monitors = new Map();
  const edits = new Map();
  const documentReads = new Map();
  db.prepare("UPDATE edit_proposal SET status='Interrupted',result='Verify checkout and Crane ledger before proposing another edit.' WHERE status='Running'").run();
  db.prepare("UPDATE assessment SET status='Interrupted', result='The app exited before recording an outcome.' WHERE status IN ('Running','Queued')").run();

  function cancelQueued(run) {
    if (queue.delete(run))db.prepare("UPDATE assessment SET status='Cancelled',result='Cancelled before starting.' WHERE id=? AND status='Queued'").run(run);
  }
  function cancelAttachmentChats(project,folder) {
    const rows=db.prepare(`SELECT DISTINCT account,task FROM task_attachment WHERE project=? ${folder ? "AND folder=?" : ""}`)
      .all(...(folder ? [project,folder] : [project]));
    for(const row of rows)cancelTaskChat(row.account,row.task);
  }
  function cancelProject(project, folder) {
    cancelAttachmentChats(project,folder);
    for(const [run,item] of queue)if(item.project===project && (!folder || item.folder===folder))cancelQueued(run);
    for (const item of [...edits.values(),...monitors.values(),...documentReads.values()]) if (item.project === project && (!folder || folder === item.folder)) item.controller.abort();
    for (const run of active.values()) {
      if (run.project === project && (!folder || folder === run.folder)) run.controller.abort();
    }
  }
  db.prepare("UPDATE assessment SET status='Interrupted',result='The queue was interrupted before completion.' WHERE status='Queued'").run();
  db.prepare("UPDATE assessment_step SET status='Interrupted' WHERE status='Running'").run();
  function handle(name, action) {
    ipcMain.handle("workspace:" + name, (_event, data) => {
      const check = authorize(data.account);
      return action(data, check);
    });
  }

  function ownAgent(d) {
    const a = db.prepare("SELECT * FROM agent WHERE account=? AND id=?").get(d.account,d.id);
    if (!a) throw new Error("Agent unavailable.");
    return a;
  }
  handle("teams",d=>teams.list(d.account));
  handle("teamCreate",d=>teams.create(d.account,d.name));
  handle("teamInvite",d=>teams.invite(d.account,d.team,d.identity));
  handle("teamMember",d=>teams.membership(d.account,d.team,d.target,d.change));
  handle("teamDetails",d=>teams.details(d.account,d.team));
  handle("teamShare",async(d,check)=>{
    teams.member(d.account,d.team);
    const agent=ownAgent(d);
    const choice=await dialog.showMessageBox(parent(),{type:"question",message:"Share this agent template with team members on this device?",
      detail:agent.name+"\n"+agent.instructions,buttons:["Cancel","Share these instructions"],defaultId:0,cancelId:0});
    check();
    if(choice.response===1) {
      if(ownAgent(d).instructions!==agent.instructions)throw new Error("The instructions changed. Review them again.");
      teams.share(d.account,d.team,d.id);
    }
  });
  handle("accountExport", async (d,check) => {
    const file = await dialog.showSaveDialog(parent(),{title:"Export private workspace data",defaultPath:"landscape-workspace.json"});
    check();
    if (file.canceled) return;
    const profile = store.profile(d.account);
    const data = {
      format:"landscape-personal-export-v1",created:new Date().toISOString(),
      profile:{name:profile.name,email:profile.email,theme:profile.theme,instructions:profile.instructions},
      agents:store.agents(d.account),projects:projects.list(d.account).map(p => projects.details(d.account,p.id)),
      conversations:store.recent(d.account).map(t => ({...t,messages:store.messages(d.account,t.id)})),
      memories:db.prepare("SELECT * FROM memory_note WHERE account=? ORDER BY id").all(d.account),
      taskAttachments:db.prepare("SELECT task,project,filename,content,decision_id,created FROM task_attachment WHERE account=? ORDER BY task,id").all(d.account),
      assessments:db.prepare("SELECT * FROM assessment WHERE account=? ORDER BY id").all(d.account)
    };
    await fs.writeFile(file.filePath,JSON.stringify(data,null,2),{flag:"wx",mode:0o600});
  });
  handle("agentExport",async (d,check) => {
    const {name,instructions,model,provider} = ownAgent(d);
    const file = await dialog.showSaveDialog(parent(),{title:"Export agent configuration",defaultPath:"landscape-agent.json"});
    check();
    if (!file.canceled) await fs.writeFile(file.filePath,JSON.stringify({format:"landscape-agent-v1",name,instructions,model,provider},null,2),{flag:"wx",mode:0o600});
  });
  handle("agentImport",async (_d,check) => {
    const choice = await dialog.showOpenDialog(parent(),{title:"Import an agent for review",properties:["openFile"],filters:[{name:"Agent configuration",extensions:["json"]}]});
    check();
    if (choice.canceled) return null;
    const handle = await fs.open(choice.filePaths[0],"r");
    try {
      if (!(await handle.stat()).isFile()) throw new Error("Choose a regular JSON file.");
      const bytes = Buffer.alloc(65537);
      const {bytesRead} = await handle.read(bytes,0,bytes.length,0);
      if (bytesRead > 65536) throw new Error("Agent configuration exceeds 64 KB.");
      const data = JSON.parse(bytes.subarray(0,bytesRead).toString("utf8"));
      const limits = {name:80,instructions:12000,model:160,provider:40};
      if (data?.format !== "landscape-agent-v1" || Object.entries(limits).some(([key,max]) =>
        typeof data[key] !== "string" || !data[key].trim() || data[key].length > max)) throw new Error("Invalid Landscape agent configuration.");
      check();
      return Object.fromEntries(Object.keys(limits).map(key => [key,data[key]]));
    } finally {await handle.close();}
  });
  handle("agentArchive", d => {
    ownAgent(d);
    db.prepare("INSERT INTO agent_settings(agent,archived) VALUES(?,1) ON CONFLICT(agent) DO UPDATE SET archived=1-archived").run(d.id);
  });
  handle("agentRevisions", d => {
    ownAgent(d);
    return db.prepare("SELECT * FROM agent_revision WHERE agent=? ORDER BY id DESC").all(d.id);
  });
  handle("agentDelete",async (d,check) => {
    const a = ownAgent(d);
    const choice = await dialog.showMessageBox(parent(),{type:"warning",message:"Delete " + a.name + " and its saved versions?",
      buttons:["Keep agent","Delete"],cancelId:0,defaultId:0});
    check();
    if (choice.response === 1) db.prepare("DELETE FROM agent WHERE id=? AND account=?").run(a.id,d.account);
  });
  handle("projects", d => projects.list(d.account));
  handle("details", d => projects.details(d.account,d.id));
  handle("save", d => projects.save(d.account,d));
  handle("archive", d => {
    const p = projects.get(d.account,d.id);
    cancelProject(d.id);
    db.prepare("UPDATE project SET archived=? WHERE id=?").run(p.archived ? 0 : 1,p.id);
  });
  handle("duplicate", d => {
    const source = projects.get(d.account,d.id);
    return projects.save(d.account,{...source,id:null,name:source.name.slice(0,94)+" copy"});
  });
  handle("delete", async (d, check) => {
    const project = projects.get(d.account,d.id);
    const {response} = await dialog.showMessageBox(parent(), {type:"warning",message:"Delete " + project.name + "?",
      detail:"This removes the project configuration and saved workflows. Conversations and original folders stay on your device.",
      buttons:["Keep project","Delete project"],defaultId:0,cancelId:0});
    check();
    if (response === 1) {cancelProject(d.id);db.prepare("DELETE FROM project WHERE id=? AND account=?").run(d.id,d.account);}
    return response===1;
  });
  handle("attach", async (d,check) => {
    projects.get(d.account,d.id);
    const selected = await dialog.showOpenDialog(parent(), {properties:["openDirectory","multiSelections"],title:"Connect project folders"});
    if (selected.canceled) return;
    const paths = await Promise.all(selected.filePaths.map(location => fs.realpath(location)));
    check();
    projects.get(d.account,d.id);
    db.transaction(() => {
      for (const location of paths) db.prepare("INSERT OR IGNORE INTO project_folder(project,location) VALUES(?,?)").run(d.id,location);
    })();
  });
  handle("detach", d => {
    projects.get(d.account,d.id);
    cancelProject(d.id,d.folder);
    db.prepare("DELETE FROM project_folder WHERE project=? AND id=?").run(d.id,d.folder);
  });
  handle("chats", d => db.prepare(`SELECT r.*,t.title,pt.project,p.name AS project_name,assigned.agent,a.name AS agent_name
    FROM chat_run r JOIN task t ON r.task=t.id LEFT JOIN project_task pt ON pt.task=t.id
    LEFT JOIN project p ON p.id=pt.project AND p.account=r.account
    LEFT JOIN task_assignee assigned ON assigned.task=t.id LEFT JOIN agent a ON a.id=assigned.agent AND a.account=r.account
    WHERE r.account=? ORDER BY r.id DESC LIMIT 200`).all(d.account));
  handle("schedules",d=>db.prepare(`SELECT s.workflow,s.interval_ms,s.next_at,w.name,w.project,p.name AS project_name,f.location
    FROM workflow_schedule s JOIN assessment_workflow w ON w.id=s.workflow
    JOIN project p ON p.id=w.project JOIN project_folder f ON f.id=w.folder
    WHERE p.account=? ORDER BY s.next_at,w.name`).all(d.account));
  handle("branch", d => db.transaction(() => {
    const old = db.prepare("SELECT * FROM task WHERE account=? AND id=?").get(d.account,d.task);
    if (!old) throw new Error("Task unavailable.");
    const id = db.prepare("INSERT INTO task(account,title) VALUES(?,?)").run(d.account,("Branch of " + old.title).slice(0,100)).lastInsertRowid;
    db.prepare("INSERT INTO message(task,role,body,provider,model,created) SELECT ?,role,body,provider,model,created FROM message WHERE task=? ORDER BY id").run(id,old.id);
    db.prepare("INSERT INTO task_agent(task,instructions) SELECT ?,instructions FROM task_agent WHERE task=?").run(id,old.id);
    db.prepare("INSERT INTO task_assignee(task,agent) SELECT ?,agent FROM task_assignee WHERE task=?").run(id,old.id);
    db.prepare("INSERT INTO project_task(task,project) SELECT ?,project FROM project_task WHERE task=?").run(id,old.id);
    return id;
  })());
  handle("projectExport",async (d,check) => {
    const {project,workflows} = projects.details(d.account,d.id);
    const file = await dialog.showSaveDialog(parent(),{title:"Export project configuration",defaultPath:"landscape-project.json"});
    check();
    if (file.canceled) return;
    const {name,description,instructions,memory} = project;
    await fs.writeFile(file.filePath,JSON.stringify({format:"landscape-project-v1",name,description,instructions,memory,
      workflows:workflows.map(w=>({name:w.name,operation:w.operation}))},null,2),{flag:"wx",mode:0o600});
  });
  handle("notes", d => db.prepare("SELECT * FROM memory_note WHERE account=? ORDER BY pinned DESC,updated DESC,id DESC").all(d.account));
  handle("noteSave", d => store.memory.save(d.account,d));
  handle("noteRemove", d => db.prepare("DELETE FROM memory_note WHERE account=? AND id=?").run(d.account,d.id).changes);
  handle("contexts", d => db.prepare(`SELECT r.created,r.provider,r.model,c.instructions,c.message_ids,c.sources FROM request_context c
    JOIN chat_run r ON r.id=c.run WHERE r.account=? AND r.task=? ORDER BY r.id DESC`).all(d.account,d.task));
  handle("summary",d=>{
    const days = d.days===7 ? 7 : 1;
    const period="-"+days+" days";
    return {
      chats:db.prepare("SELECT provider,model,status,count(*) AS count FROM chat_run WHERE account=? AND created>=datetime('now',?) GROUP BY provider,model,status ORDER BY count DESC").all(d.account,period),
      tools:db.prepare("SELECT operation,status,count(*) AS count FROM assessment WHERE account=? AND created>=datetime('now',?) GROUP BY operation,status ORDER BY count DESC").all(d.account,period),
      usage:db.prepare("SELECT count(*) AS coverage,sum(input_tokens) AS input,sum(output_tokens) AS output FROM run_usage u JOIN chat_run r ON r.id=u.run WHERE r.account=? AND r.created>=datetime('now',?)").get(d.account,period)
    };
  });
  handle("preferences",d=>db.prepare("SELECT retention,provider,model FROM account_preferences WHERE account=?").get(d.account)||{retention:0});
  handle("retention",async(d,check)=>{
    if(![0,30,90,365].includes(d.days))throw new Error("Choose a supported retention period.");
    if(d.days){
      const choice=await dialog.showMessageBox(parent(),{type:"warning",message:"Automatically clear older conversations?",
        detail:"Remove eligible task history, reports, request context and task notes older than "+d.days+" days. Running work and pending approvals are kept.",
        buttons:["Cancel","Set retention"],defaultId:0,cancelId:0});
      check();if(choice.response!==1)return;
    }
    db.prepare("INSERT INTO account_preferences(account,retention) VALUES(?,?) ON CONFLICT(account) DO UPDATE SET retention=excluded.retention").run(d.account,d.days);
    if(d.days)store.pruneHistory(d.account,d.days);
  });
  handle("clearHistory",async(d,check)=>{
    const choice=await dialog.showMessageBox(parent(),{type:"warning",message:"Permanently clear this account's task history?",
      detail:"Eligible conversations, reports, request context and task notes will be deleted. Export the workspace first to keep a copy. Projects, agents, original files and pending work stay available.",
      buttons:["Keep history","Delete task history"],defaultId:0,cancelId:0});
    check();return choice.response===1 ? store.pruneHistory(d.account,0):0;
  });
  handle("approvals", d => db.prepare(`SELECT a.id,a.status,a.operation,a.task,p.name AS project,r.explanation,r.decision,r.decided
    FROM assessment a JOIN assessment_request r ON r.run=a.id LEFT JOIN project p ON p.id=a.project
    WHERE a.account=? ORDER BY (a.status='Waiting for approval') DESC,a.id DESC LIMIT 200`).all(d.account));
  handle("activity", d => projects.activity(d.account));
  handle("report", d => db.prepare("SELECT * FROM assessment WHERE account=? AND task=?").get(d.account,d.task) || null);
  handle("export", async (d,check) => {
    const run = db.prepare("SELECT * FROM assessment WHERE account=? AND id=?").get(d.account,d.run);
    if (!run || !run.result) throw new Error("Report unavailable.");
    const file = await dialog.showSaveDialog(parent(),{title:"Export assessment",defaultPath:"landscape-assessment-" + run.id + ".txt"});
    check();
    if (!file.canceled) await fs.writeFile(file.filePath,run.result,{flag:"wx",mode:0o600});
  });
  handle("move", d => {
    const previous=db.prepare("SELECT project FROM project_task WHERE task=?").get(d.task)?.project;
    if(previous!==d.id)cancelTaskChat(d.account,d.task);
    projects.attachTask(d.account,d.id,d.task);
  });
  handle("cancel", d => {
    if(queue.get(d.run)?.account===d.account)cancelQueued(d.run);
    const run = active.get(d.run);
    if (run?.account === d.account) run.controller.abort();
  });
  function workflowFor(d) {
    projects.get(d.account,d.id);
    const workflow = db.prepare("SELECT * FROM assessment_workflow WHERE project=? AND id=?").get(d.id,d.workflow);
    if (!workflow) throw new Error("Workflow unavailable.");
    return workflow;
  }
  function workflowSteps(id) {
    return JSON.parse(db.prepare("SELECT steps FROM workflow_version WHERE workflow=? ORDER BY id DESC LIMIT 1").get(id).steps);
  }
  function validateWorkflow(name,steps) {
    if (typeof name !== "string" || !name.trim() || name.length>100 || !Array.isArray(steps) || steps.length<1 || steps.length>12 ||
      steps.some(step=>!Object.hasOwn(operations,step)||step==="document")) throw new Error("Choose a name and one to twelve supported steps.");
  }
  function createWorkflow(project,folder,name,steps) {
    validateWorkflow(name,steps);
    return db.transaction(() => {
      const workflow=db.prepare("INSERT INTO assessment_workflow(project,name,operation,folder) VALUES(?,?,?,?)").run(project,name.trim(),steps[0],folder).lastInsertRowid;
      db.prepare("INSERT INTO workflow_version(workflow,name,steps) VALUES(?,?,?)").run(workflow,name.trim(),JSON.stringify(steps));
      return workflow;
    })();
  }
  handle("workflowCreate",d=>{
    projects.folder(d.account,d.id,d.folder);
    return createWorkflow(d.id,d.folder,d.name,d.steps);
  });
  handle("workflowCopy",d=>{
    const source=workflowFor(d);
    return createWorkflow(d.id,source.folder,source.name.slice(0,94)+" copy",workflowSteps(source.id));
  });
  handle("workflowExport",async(d,check)=>{
    const source=workflowFor(d);
    const data={format:"landscape-workflow-v1",name:source.name,steps:workflowSteps(source.id)};
    const dest=await dialog.showSaveDialog(parent(),{title:"Export workflow",defaultPath:"landscape-workflow.json"});
    check();
    if(!dest.canceled)await fs.writeFile(dest.filePath,JSON.stringify(data,null,2),{mode:0o600,flag:"wx"});
  });
  handle("workflowImport",async(d,check)=>{
    projects.folder(d.account,d.id,d.folder);
    const choice=await dialog.showOpenDialog(parent(),{properties:["openFile"],filters:[{name:"Workflow configuration",extensions:["json"]}]});
    if(choice.canceled)return null;
    check();
    const file=await fs.open(choice.filePaths[0],"r");
    let data;
    try {
      if(!(await file.stat()).isFile())throw new Error("Choose a workflow JSON file.");
      const bytes=Buffer.alloc(8193);
      const {bytesRead}=await file.read(bytes,0,bytes.length,0);
      if(bytesRead>8192)throw new Error("Workflow exceeds the configuration size limit.");
      data=JSON.parse(bytes.subarray(0,bytesRead).toString("utf8"));
    } finally {await file.close();}
    if(data?.format!=="landscape-workflow-v1")throw new Error("Unsupported workflow format.");
    validateWorkflow(data.name,data.steps);
    check();
    return {name:data.name,steps:data.steps};
  });
  handle("workflowVersions",d => {
    workflowFor(d);
    return db.prepare("SELECT * FROM workflow_version WHERE workflow=? ORDER BY id DESC").all(d.workflow);
  });
  handle("workflowEdit",d => {
    workflowFor(d);
    const name = String(d.name || "").trim();
    validateWorkflow(name,d.steps);
    db.transaction(() => {
      db.prepare("UPDATE assessment_workflow SET name=?,operation=? WHERE id=?").run(name,d.steps[0],d.workflow);
      db.prepare("INSERT INTO workflow_version(workflow,name,steps) VALUES(?,?,?)").run(d.workflow,name,JSON.stringify(d.steps));
      db.prepare("DELETE FROM workflow_schedule WHERE workflow=?").run(d.workflow);
    })();
  });
  handle("steps",d => db.prepare("SELECT s.* FROM assessment_step s JOIN assessment a ON s.run=a.id WHERE a.account=? AND a.id=? ORDER BY position").all(d.account,d.run));
  handle("workflow", d => {
    const run = db.prepare("SELECT * FROM assessment WHERE account=? AND id=? AND status='Completed'").get(d.account,d.run);
    if (run?.operation === "document") throw new Error("Select the document again for each read.");
    if (!run || !run.project) throw new Error("A completed project assessment is required.");
    projects.get(d.account,run.project);
    const folder = db.prepare("SELECT id FROM project_folder WHERE project=? AND location=?").get(run.project,run.folder);
    if (!folder) throw new Error("Reconnect the original folder first.");
    const name = String(d.name || "").trim().slice(0,100);
    if (!name) throw new Error("Name your workflow.");
    const savedPlan = db.prepare("SELECT steps FROM assessment_plan WHERE run=?").get(run.id);
    db.transaction(() => {
      const workflow = db.prepare("INSERT INTO assessment_workflow(project,name,operation,folder) VALUES(?,?,?,?)").run(run.project,name,run.operation,folder.id);
      db.prepare("INSERT INTO workflow_version(workflow,name,steps) VALUES(?,?,?)").run(workflow.lastInsertRowid,name,savedPlan?.steps || JSON.stringify([run.operation]));
    })();
  });
  handle("schedule",async (d,check) => {
    projects.get(d.account,d.id);
    const item = db.prepare("SELECT * FROM assessment_workflow WHERE project=? AND id=?").get(d.id,d.workflow);
    const version = db.prepare("SELECT steps FROM workflow_version WHERE workflow=? ORDER BY id DESC LIMIT 1").get(d.workflow);
    if (!item || item.operation !== "inventory" || (version && version.steps !== '["inventory"]')) throw new Error("Only folder structure workflows support scheduled runs.");
    if (!d.days) {db.prepare("DELETE FROM workflow_schedule WHERE workflow=?").run(item.id);return;}
    if (effectiveMode(d.id,null)!=="Autonomous") throw new Error("Choose Autonomous project mode before enabling a schedule.");
    if (![1,7].includes(d.days)) throw new Error("Choose daily or weekly.");
    if (permission(d.id,item.operation) === "Deny") throw new Error("This operation is denied in project permissions.");
    const folder = projects.folder(d.account,d.id,item.folder);
    const {response} = await dialog.showMessageBox(parent(),{type:"question",message:"Authorize recurring folder inspections?",
      detail:`${folder.location}\nEvery ${d.days} day(s) while signed in and Landscape is open. Read top-level names and save the report locally. One missed run is caught up when you return.`,
      buttons:["Cancel","Enable schedule"],defaultId:0,cancelId:0});
    check();
    if (response !== 1) return;
    projects.folder(d.account,d.id,item.folder);
    const currentVersion = db.prepare("SELECT id,steps FROM workflow_version WHERE workflow=? ORDER BY id DESC LIMIT 1").get(d.workflow);
    if (currentVersion?.steps !== '["inventory"]' || permission(d.id,"inventory") === "Deny") throw new Error("Workflow permissions or steps changed. Review the schedule again.");
    const interval = d.days * 86400000;
    db.prepare("INSERT OR REPLACE INTO workflow_schedule(workflow,interval_ms,next_at,location) VALUES(?,?,?,?)")
      .run(item.id,interval,Date.now()+interval,folder.location);
  });
  handle("workflowRemove", d => {
    projects.get(d.account,d.id);
    db.prepare("DELETE FROM assessment_workflow WHERE project=? AND id=?").run(d.id,d.workflow);
  });
  const modes=["Chat","Read","Assist","Autonomous"];
  function modeOf(kind,id) {
    if(!id)return null;
    return db.prepare(`SELECT mode FROM ${kind}_mode WHERE ${kind}=?`).get(id)?.mode;
  }
  function effectiveMode(project,task) {
    const agent=task ? db.prepare("SELECT agent FROM task_assignee WHERE task=?").get(task)?.agent : null;
    const configured=[modeOf("project",project) || "Autonomous",modeOf("task",task),modeOf("agent",agent)].filter(Boolean);
    return modes[Math.min(...configured.map(mode=>modes.indexOf(mode)))];
  }
  function modeAllows(project,task,operation) {
    const minimum=["rustTests","rustBuild","nodeTests","edit"].includes(operation) ? 2 : 1;
    return modes.indexOf(effectiveMode(project,task))>=minimum;
  }
  function ownedMode(d) {
    if(!["project","agent","task"].includes(d.kind))throw new Error("Invalid mode scope.");
    if(!db.prepare(`SELECT id FROM ${d.kind} WHERE account=? AND id=?`).get(d.account,d.id))throw new Error("Scope unavailable.");
  }
  handle("mode",d=>{
    ownedMode(d);
    const project=d.kind==="project"?d.id:d.kind==="task"?db.prepare("SELECT project FROM project_task WHERE task=?").get(d.id)?.project:null;
    return {mode:modeOf(d.kind,d.id)||"Inherit",effective:d.kind==="agent"?modeOf("agent",d.id)||"Inherit":effectiveMode(project,d.kind==="task"?d.id:null)};
  });
  handle("setMode",async(d,check)=>{
    ownedMode(d);
    if(![...modes,"Inherit"].includes(d.mode))throw new Error("Invalid execution mode.");
    const previous=modeOf(d.kind,d.id)||"Autonomous";
    if(modes.indexOf(d.mode==="Inherit"?"Autonomous":d.mode)>modes.indexOf(previous)){
      const choice=await dialog.showMessageBox(parent(),{message:"Increase the execution mode?",detail:d.kind+" mode: "+d.mode+". Project permissions and Crane policies still apply.",
        buttons:["Cancel","Change mode"],defaultId:0,cancelId:0});
      check();ownedMode(d);
      if(choice.response!==1)return;
    }
    if(d.mode==="Inherit")db.prepare(`DELETE FROM ${d.kind}_mode WHERE ${d.kind}=?`).run(d.id);
    else db.prepare(`INSERT OR REPLACE INTO ${d.kind}_mode VALUES(?,?)`).run(d.id,d.mode);
    if(d.kind==="project" && d.mode==="Chat")cancelProject(d.id);
    for(const edit of edits.values())if(modes.indexOf(effectiveMode(edit.project,edit.task))<2)edit.controller.abort();
  });
  function permission(project,operation) {
    return db.prepare("SELECT permission FROM project_tool_rule WHERE project=? AND operation=?").get(project,operation)?.permission || "Ask";
  }
  const editsApi = require("./edits");
  handle("edits",d => db.prepare("SELECT * FROM edit_proposal WHERE account=? ORDER BY id DESC").all(d.account).map(item=>({...item,diff:editsApi.unifiedDiff(item.filename,item.original,item.replacement)})));
  handle("exportPatch",async(d,check)=>{
    const item=db.prepare("SELECT * FROM edit_proposal WHERE id=? AND account=?").get(d.proposal,d.account);
    if(!item)throw new Error("Proposal unavailable.");
    const choice=await dialog.showSaveDialog(parent(),{title:"Export proposed patch",defaultPath:item.filename+".patch"});
    check();
    if(!choice.canceled)await fs.writeFile(choice.filePath,editsApi.unifiedDiff(item.filename,item.original,item.replacement),{flag:"wx",mode:0o600});
  });
  function editFolder(d) {
    const row = db.prepare("SELECT project FROM project_task JOIN task ON task.id=project_task.task WHERE task.id=? AND task.account=?").get(d.task,d.account);
    if (row?.project !== d.id) throw new Error("Open a conversation assigned to this project.");
    const folder = projects.folder(d.account,d.id,d.folder);
    if(modes.indexOf(effectiveMode(d.id,d.task))<2)throw new Error("This task needs Assist mode or higher to propose edits.");
    if (permission(d.id,"edit") === "Deny" || permission(d.id,"document") === "Deny") throw new Error("Project permissions deny governed edits.");
    return folder;
  }
  handle("proposeEdit",async (d,check) => {
    const target = editFolder(d);
    const reply = store.messages(d.account,d.task).findLast(m=>m.role==="assistant");
    if (!reply) throw new Error("First ask the model for the complete replacement text of one file.");
    const proposed = editsApi.replacement(reply.body);
    const pick = await dialog.showOpenDialog(parent(),{properties:["openFile"],defaultPath:target.location,title:"Select a tracked file for the replacement proposal"});
    check();
    if (pick.canceled) return;
    if (path.dirname(pick.filePaths[0]) !== target.location) throw new Error("Select a file in the connected folder root.");
    const filename = editsApi.checkedName(path.basename(pick.filePaths[0]));
    const choice = await dialog.showMessageBox(parent(),{type:"question",message:"Prepare a replacement for "+filename+"?",
      detail:"Read the original through Crane and save it with the latest model reply locally for review.",buttons:["Cancel","Prepare proposal"],defaultId:0,cancelId:0});
    check();
    if(choice.response !== 1)return;
    const original = await editsApi.scopedFile(crane,target.location,filename,"read");
    check();editFolder(d);
    if (original===proposed) throw new Error("The proposal contains no changes.");
    db.prepare("INSERT INTO edit_proposal(account,project,task,folder_id,folder,filename,original,replacement,status) VALUES(?,?,?,?,?,?,?,?,'Waiting for approval')")
      .run(d.account,d.id,d.task,d.folder,target.location,filename,original,proposed);
  });
  handle("reviewEdit",async (d,check) => {
    const item = db.prepare("SELECT * FROM edit_proposal WHERE id=? AND account=? AND status='Waiting for approval'").get(d.proposal,d.account);
    if (!item) throw new Error("Proposal unavailable or already resolved.");
    if (d.choice === "deny") {db.prepare("UPDATE edit_proposal SET status='Denied' WHERE id=?").run(item.id);return;}
    if (d.choice !== "approve" || process.platform !== "linux") throw new Error("Applying requires Linux and a healthy Crane isolated worker.");
    const validate = () => {
      check();
      const target = editFolder({account:d.account,id:item.project,folder:item.folder_id,task:item.task});
      if (target.location !== item.folder) throw new Error("Folder grant changed.");
    };
    validate();
    const choice = await dialog.showMessageBox(parent(),{type:"question",message:"Apply this reviewed replacement?",
      detail:path.join(item.folder,item.filename)+"\nCrane will run the change in isolation and verify promotion.",buttons:["Cancel","Apply once"],defaultId:0,cancelId:0});
    validate();
    if(choice.response!==1)return;
    if (edits.has(item.folder)) throw new Error("Another edit is running in this folder.");
    if(!db.prepare("UPDATE edit_proposal SET status='Running' WHERE id=? AND status='Waiting for approval'").run(item.id).changes) throw new Error("Proposal already resolved.");
    const controller=new AbortController();
    edits.set(item.folder,{controller,task:item.task,project:item.project,folder:item.folder_id});
    try {
      const receipt = await editsApi.applyChange(crane,item,validate,controller.signal);
      db.prepare("UPDATE edit_proposal SET status='Verified',result=? WHERE id=?").run(JSON.stringify(receipt),item.id);
    } catch(error) {
      db.prepare("UPDATE edit_proposal SET status='Review required',result=? WHERE id=?").run(error.message.slice(0,4000),item.id);
      throw error;
    } finally {edits.delete(item.folder);}
  });
  handle("permissions", d => {
    projects.get(d.account,d.id);
    return Object.entries({...operations,edit:"Apply reviewed file changes"}).map(([operation,label]) => ({operation,label,permission:permission(d.id,operation)}));
  });
  handle("setPermission",async (d,check) => {
    projects.get(d.account,d.id);
    if ((!Object.hasOwn(operations,d.operation) && d.operation !== "edit") || (d.operation === "edit" && d.permission === "Allow") || !["Allow","Ask","Deny"].includes(d.permission)) throw new Error("Invalid permission.");
    if (d.permission === "Allow") {
      const choice = await dialog.showMessageBox(parent(),{type:"question",message:"Allow this project operation without asking each time?",
        detail:operations[d.operation] + " in folders connected to " + projects.get(d.account,d.id).name + ". Crane restrictions still apply.",
        buttons:["Cancel","Allow"],defaultId:0,cancelId:0});
      check();
      if (choice.response !== 1) return;
    }
    projects.get(d.account,d.id);
    db.prepare("INSERT OR REPLACE INTO project_tool_rule VALUES(?,?,?)").run(d.id,d.operation,d.permission);
    if (d.permission === "Deny") {
      if (["document","edit"].includes(d.operation)) for (const item of edits.values()) if(item.project===d.id)item.controller.abort();
      if (d.operation === "document") {
        for (const item of documentReads.values()) if(item.project===d.id)item.controller.abort();
        cancelAttachmentChats(d.id);
        db.prepare("DELETE FROM task_attachment WHERE project=?").run(d.id);
      }
      if (d.operation === "sessions") {cancelProject(d.id);db.prepare("DELETE FROM session_monitor WHERE folder IN (SELECT id FROM project_folder WHERE project=?)").run(d.id);}
      for (const item of active.values()) if (item.project === d.id && item.steps.includes(d.operation)) item.controller.abort();
      db.transaction(() => {
        db.prepare("UPDATE assessment_request SET decision='Project rule denied',decided=CURRENT_TIMESTAMP WHERE run IN (SELECT id FROM assessment WHERE project=? AND operation=? AND status='Waiting for approval')").run(d.id,d.operation);
        db.prepare("UPDATE assessment SET status='Denied',result='The project permission is Deny.' WHERE project=? AND operation=? AND status='Waiting for approval'").run(d.id,d.operation);
        if (d.operation === "inventory") db.prepare("DELETE FROM workflow_schedule WHERE workflow IN (SELECT id FROM assessment_workflow WHERE project=? AND operation='inventory')").run(d.id);
      })();
    }
  });
  handle("attachments",d => projects.attachments(d.account,d.task).map(({id,filename,decision_id,created})=>({id,filename,decision_id,created})));
  handle("removeAttachment",d => {
    const item=db.prepare("SELECT id FROM task_attachment WHERE id=? AND account=? AND task=?").get(d.attachment,d.account,d.task);
    if(!item)throw new Error("Attachment unavailable.");
    db.prepare("DELETE FROM task_attachment WHERE id=?").run(item.id);
    cancelTaskChat(d.account,d.task);
  });
  handle("attachDocument",async(d,check) => {
    const target=projects.folder(d.account,d.id,d.folder);
    if(!modeAllows(d.id,d.task,"document"))throw new Error("This task needs Read mode or higher to attach a project document.");
    if(permission(d.id,"document")==="Deny")throw new Error("Project permissions deny document access.");
    let task=d.task == null ? null : Number(d.task);
    if(task!==null) {
      const current=db.prepare(`SELECT pt.project FROM project_task pt JOIN task t ON t.id=pt.task
        WHERE t.account=? AND t.id=?`).get(d.account,task);
      if(current?.project!==d.id)throw new Error("Open a conversation assigned to this project.");
    }
    const selected=await dialog.showOpenDialog(parent(),{properties:["openFile"],defaultPath:target.location,
      filters:[{name:"Text documents",extensions:["md","rst","txt"]}],title:"Choose a project document to attach"});
    check();
    if(selected.canceled)return null;
    const relative=path.relative(path.resolve(target.location),path.resolve(selected.filePaths[0]));
    if(!relative || path.isAbsolute(relative) || relative===".." || relative.startsWith(".."+path.sep) || relative.includes(path.sep)) {
      throw new Error("Choose a text document directly inside the connected project folder.");
    }
    const filename=path.basename(relative);
    const choice=await dialog.showMessageBox(parent(),{type:"question",message:"Attach "+filename+" to this conversation?",
      detail:path.join(target.location,filename)+"\n\nLandscape will verify read access with Crane and keep a local snapshot. The document contents will be included in future messages sent to the provider selected for this conversation. The original file will not be changed.",
      buttons:["Cancel","Attach and allow future sharing"],defaultId:0,cancelId:0});
    check();
    if(choice.response!==1)return null;
    projects.folder(d.account,d.id,d.folder);
    if(!modeAllows(d.id,task,"document") || permission(d.id,"document")==="Deny")throw new Error("Project permissions or execution mode changed.");
    if(documentReads.size>=2)throw new Error("Two project documents are already being checked. Try again shortly.");
    const key=Symbol("document-read"),controller=new AbortController();
    documentReads.set(key,{project:d.id,folder:d.folder,controller});
    try {
      const content=await inspectDocument("document",target.location,crane,controller.signal,filename);
      check();controller.signal.throwIfAborted();
      if(Buffer.byteLength(content)>25000)throw new Error("The authorized document is too large to attach.");
      const decision=/^Crane decision: ([^\r\n]+)/m.exec(content)?.[1];
      if(!decision)throw new Error("Crane did not return a verifiable read decision.");
      projects.folder(d.account,d.id,d.folder);
      if(!modeAllows(d.id,task,"document") || permission(d.id,"document")==="Deny")throw new Error("Project permissions or execution mode changed.");
      if(task!==null) {
        const current=db.prepare("SELECT project FROM project_task WHERE task=?").get(task);
        if(current?.project!==d.id)throw new Error("The conversation changed projects.");
        const duplicate=db.prepare("SELECT id FROM task_attachment WHERE task=? AND folder=? AND filename=?").get(task,d.folder,filename);
        if(duplicate)throw new Error("This document is already attached. Remove it before attaching an updated copy.");
      }
      const currentAttachments=task===null ? [] : projects.attachments(d.account,task);
      if(currentAttachments.length>=8 || currentAttachments.reduce((size,item)=>size+Buffer.byteLength(item.content),0)+Buffer.byteLength(content)>96000) {
        throw new Error("This conversation has reached its project document context limit. Remove an attachment before adding another.");
      }
      const attachedTask=db.transaction(() => {
        let taskId=task;
        if(taskId===null) {
          taskId=Number(db.prepare("INSERT INTO task(account,title) VALUES(?,?)").run(d.account,("Review "+filename).slice(0,100)).lastInsertRowid);
          db.prepare("INSERT INTO project_task(task,project) VALUES(?,?)").run(taskId,d.id);
        }
        db.prepare("INSERT INTO task_attachment(account,task,project,folder,filename,content,decision_id) VALUES(?,?,?,?,?,?,?)")
          .run(d.account,taskId,d.id,d.folder,filename,content,decision);
        return taskId;
      })();
      return {task:attachedTask,filename};
    } finally {documentReads.delete(key);}
  });
  function getRequest(account,run) {
    const item = db.prepare(`SELECT a.*,r.folder_id,r.document,r.fingerprint,r.explanation,r.decision,r.decided
      FROM assessment a JOIN assessment_request r ON r.run=a.id WHERE a.account=? AND a.id=?`).get(account,run);
    if (!item) throw new Error("Request unavailable.");
    return item;
  }
  async function fingerprint(location,documentName) {
    const stat = await fs.lstat(path.join(location,documentName || ""),{bigint:true});
    if (stat.isSymbolicLink() || (documentName ? !stat.isFile() : !stat.isDirectory())) throw new Error("The selected resource changed.");
    const parts = [stat.dev,stat.ino];
    if (documentName) parts.push(stat.size,stat.mtimeNs,stat.ctimeNs);
    return parts.join(":");
  }
  async function decide(account,run,choice,check) {
    const item = getRequest(account,run);
    if (item.status !== "Waiting for approval") throw new Error("This request has already been resolved.");
    const plan = db.prepare("SELECT * FROM assessment_plan WHERE run=?").get(run);
    const steps = plan ? JSON.parse(plan.steps) : [item.operation];
    let reason = choice;
    if (choice !== "Denied by user") {
      try {
        const folder = projects.folder(account,item.project,item.folder_id);
        if (folder.location !== item.folder || await fingerprint(item.folder,item.document) !== item.fingerprint) reason = "Resource changed";
      } catch {reason = "Resource unavailable";}
      check();
      try {projects.folder(account,item.project,item.folder_id);} catch {reason = "Resource unavailable";}
      const currentRules = steps.map(step => permission(item.project,step));
      if(steps.some(step=>!modeAllows(item.project,item.task,step)))reason="Execution mode denied";
      if (currentRules.includes("Deny")) reason = "Project rule denied";
      else if (choice === "Project permission" && currentRules.includes("Ask") && reason === choice) return;
    }
    const approved = ["Approved once","Scheduled permission","Project permission"].includes(reason);
    const queued = approved && active.size >= 4;
    if(queued && queue.size>=100)throw new Error("The local queue is full. Review this request when another assessment finishes.");
    db.transaction(() => {
      const updated = db.prepare("UPDATE assessment SET status=?,result=? WHERE account=? AND id=? AND status='Waiting for approval'")
        .run(approved ? (queued ? "Queued" : "Running") : "Denied",approved ? "" : reason,account,run);
      if (!updated.changes) throw new Error("This request has already been resolved.");
      db.prepare("UPDATE assessment_request SET decision=?,decided=CURRENT_TIMESTAMP WHERE run=?").run(reason,run);
    })();
    if (!approved) return;
    if(queued) {
      queue.set(run,{account,project:item.project,folder:item.folder_id,launch});
      return;
    }
    launch();
    function launch() {
    const controller = new AbortController();
    active.set(run,{account,project:item.project,folder:item.folder_id,operation:item.operation,steps,controller});
    async function finish() {
      let status = "Completed", result;
      try {
        const results = [];
        for (const [position,operation] of steps.entries()) {
          check();
          controller.signal.throwIfAborted();
          projects.folder(account,item.project,item.folder_id);
          if(!modeAllows(item.project,item.task,operation))throw new Error("Execution mode denies this operation.");
          if(await fingerprint(item.folder,item.document)!==item.fingerprint)throw new Error("The authorized resource changed.");
          check();controller.signal.throwIfAborted();
          if (permission(item.project,operation) === "Deny" || (reason==="Project permission" && permission(item.project,operation)!=="Allow")) throw new Error("Project permissions denied " + operations[operation]);
          db.prepare("INSERT INTO assessment_step(run,position,operation,status) VALUES(?,?,?,'Running')").run(run,position,operation);
          const output = await inspect(operation,item.folder,crane,controller.signal,item.document);
          check();
          controller.signal.throwIfAborted();
          db.prepare("UPDATE assessment_step SET status='Completed',result=? WHERE run=? AND position=?").run(output,run,position);
          results.push(steps.length === 1 ? output : operations[operation] + "\n" + output);
        }
        result = results.join("\n\n");
        check();
        controller.signal.throwIfAborted();
      } catch (error) {
        status = controller.signal.aborted ? "Cancelled" : error.assessmentStatus || "Failed";
        result = status === "Cancelled" ? "Cancelled before completion." : error.message.slice(0,262144);
        db.prepare("UPDATE assessment_step SET status=?,result=? WHERE run=? AND status='Running'").run(status,result,run);
      }
      db.prepare("UPDATE assessment SET status=?,result=? WHERE id=?").run(status,result,run);
      notify(account,status);
    }
    finish().catch(() => notify(account,"result unavailable")).finally(() => {
      active.delete(run);
      const next=queue.entries().next().value;
      if(next) {
        queue.delete(next[0]);
        if(db.prepare("UPDATE assessment SET status='Running' WHERE id=? AND status='Queued'").run(next[0]).changes)next[1].launch();
      }
    });
    }
  }
  handle("decision",async (d,check) => {
    if (!["approve","deny"].includes(d.choice)) throw new Error("Choose approve or deny.");
    await decide(d.account,d.run,d.choice === "approve" ? "Approved once" : "Denied by user",check);
  });
  async function startAssessment(d,check,schedule) {
    let {operation,folder} = d;
    let plan;
    if (d.workflow) {
      const workflow = db.prepare("SELECT * FROM assessment_workflow WHERE project=? AND id=?").get(d.id,d.workflow);
      if (!workflow) throw new Error("Workflow unavailable.");
      ({operation,folder} = workflow);
      plan = db.prepare("SELECT name,steps FROM workflow_version WHERE workflow=? ORDER BY id DESC LIMIT 1").get(d.workflow);
    }
    if (!Object.hasOwn(operations,operation)) throw new Error("Unsupported tool.");
    const target = projects.folder(d.account,d.id,folder);
    if(effectiveMode(d.id,null)==="Chat") throw new Error("Chat mode disables local tools.");
    if(schedule && effectiveMode(d.id,null)!=="Autonomous")throw new Error("Scheduled work requires Autonomous project mode.");
    let documentName;
    if (operation === "document") {
      const pick = await dialog.showOpenDialog(parent(), {properties:["openFile"],defaultPath:target.location,
        filters:[{name:"Text documents",extensions:["md","rst","txt"]}]});
      check();
      if (pick.canceled) return null;
      const selected = pick.filePaths[0];
      if (path.dirname(selected) !== target.location) throw new Error("Select a document directly inside the connected folder.");
      documentName = path.basename(selected);
    }
    const detail = {rustTests:"Execute cargo test --locked --offline in a disposable Crane checkout. The repository's build and test code runs under the session policy.",
      rustBuild:"Execute cargo build --locked --offline in a disposable Crane checkout. Build outputs stay in the worker.",
      nodeTests:"Execute npm --offline test in a disposable Crane checkout. The repository's test scripts run under the session policy.",
      sessions:"Read the sessions reported by Crane in this connected repository.",scope:"Run Crane scope inspect.",validate:"Compare current scope with the signed baseline using Crane scope diff.",impact:"Analyze staged Git changes with Crane impact. This is an advisory report.",
      verify:"Assess HEAD against its first parent using the local PR verifier. Require evidence and skip candidate code execution. No GitHub checks are published.",
      discover:"Inspect up to 4,000 project entries through depth 4, skipping generated and dependency folders. Read root package manifests only to identify languages and frameworks. Do not read source, tests or instruction contents, and do not execute project code.",
      adapters:"Request a one-time report from Crane on this machine?s agent adapters. Availability alone does not establish an active or protected session.",
      evidence:"Inspect evidence sources available to this repository.",insights:"Generate the repository insight report from local Crane records.",
      document:"Check Crane read permission and save this document in the local report: " + documentName,
      inventory:"Read top-level names and identify project markers."};
    const steps = plan ? JSON.parse(plan.steps) : [operation];
    if (schedule && (steps.length !== 1 || steps[0] !== "inventory")) throw new Error("Scheduled authorization covers only the folder inventory.");
    const label = plan?.name || operations[operation];
    const rules = steps.map(step=>permission(d.id,step));
    const rule = rules.includes("Deny") ? "Deny" : rules.includes("Ask") ? "Ask" : "Allow";
    const identity = rule === "Deny" ? null : await fingerprint(target.location,documentName);
    check();
    const explanation = target.location + "\n\n" + steps.map(step=>detail[step]).join("\n") + " Save the result locally.";
    const {task,run} = db.transaction(() => {
      const task = store.append(d.account,null,"user",schedule ? label + " (scheduled)" : label,"Landscape","Local assessment");
      projects.attachTask(d.account,d.id,task);
      const run = db.prepare("INSERT INTO assessment(account,project,task,operation,folder,status) VALUES(?,?,?,?,?,'Waiting for approval')")
        .run(d.account,d.id,task,operation,target.location).lastInsertRowid;
      if (plan) db.prepare("INSERT INTO assessment_plan VALUES(?,?,?)").run(run,plan.name,plan.steps);
      db.prepare("INSERT INTO assessment_request(run,folder_id,document,fingerprint,explanation) VALUES(?,?,?,?,?)")
        .run(run,folder,documentName || null,identity,explanation);
      return {task,run};
    })();
    if (rule === "Deny" || schedule || rule === "Allow") {
      await decide(d.account,run,schedule ? "Scheduled permission" : "Project permission",check);
    } else {
      const {response} = await dialog.showMessageBox(parent(),{type:"question",message:label + "?",detail:explanation,
        buttons:["Deny","Approve once","Review in Activity"],defaultId:0,cancelId:2});
      check();
      if (response !== 2) await decide(d.account,run,response === 1 ? "Approved once" : "Denied by user",check);
    }
    return {task,run};
  }
  handle("run",(d,check) => startAssessment(d,check,false));
  handle("monitors",d => db.prepare(`SELECT m.*,f.location,p.name,p.id AS project FROM session_monitor m
    JOIN project_folder f ON f.id=m.folder JOIN project p ON p.id=f.project WHERE p.account=? ORDER BY p.name`).all(d.account));
  handle("monitor",async (d,check) => {
    projects.get(d.account,d.id);
    const target = db.prepare("SELECT * FROM project_folder WHERE project=? AND id=?").get(d.id,d.folder);
    if (!target) throw new Error("Folder unavailable.");
    if (!d.enabled) {
      db.prepare("DELETE FROM session_monitor WHERE folder=?").run(d.folder);
      monitors.get(d.folder)?.controller.abort();
      return;
    }
    projects.folder(d.account,d.id,d.folder);
    if (permission(d.id,"sessions") === "Deny") throw new Error("Project permissions deny session inspection.");
    const choice = await dialog.showMessageBox(parent(),{message:"Monitor observable Crane sessions?",type:"question",
      detail:target.location + "\nRead Crane session list about once a minute while this account is signed in. Store the latest report locally. Cloud sessions may be invisible.",
      buttons:["Cancel","Enable monitoring"],defaultId:0,cancelId:0});
    check();
    if (choice.response !== 1) return;
    projects.folder(d.account,d.id,d.folder);
    if (permission(d.id,"sessions") === "Deny") throw new Error("Session inspection is denied.");
    db.prepare("INSERT OR IGNORE INTO session_monitor(folder) VALUES(?)").run(d.folder);
  });
  async function pollMonitor(account) {
    const item = db.prepare(`SELECT m.folder,f.location,p.id AS project FROM session_monitor m JOIN project_folder f ON m.folder=f.id
      JOIN project p ON p.id=f.project WHERE p.account=? AND p.archived=0 AND m.next_at<=? ORDER BY next_at,folder LIMIT 1`).get(account,Date.now());
    if (!item || effectiveMode(item.project,null)==="Chat" || monitors.has(item.folder) || permission(item.project,"sessions") === "Deny") return;
    const check = authorize(account);
    const controller = new AbortController();
    monitors.set(item.folder,{...item,controller});
    db.prepare("UPDATE session_monitor SET next_at=? WHERE folder=?").run(Date.now()+60000,item.folder);
    let report = null, error = null;
    try {report = await inspect("sessions",item.location,crane,controller.signal);}
    catch(failure) {error = failure.message.slice(0,4000);}
    try {
      if (controller.signal.aborted) return;
      check();
      db.prepare("UPDATE session_monitor SET observed=CURRENT_TIMESTAMP,report=?,error=? WHERE folder=?").run(report,error,item.folder);
      notify(account,"updated");
    } finally {monitors.delete(item.folder);}
  }
  const nextPrune = new Map();
  async function tick(account) {
    if (!account) return;
    if(Date.now()>=(nextPrune.get(account)||0)){
      const days=db.prepare("SELECT retention FROM account_preferences WHERE account=?").get(account)?.retention;
      if(days)store.pruneHistory(account,days);
      nextPrune.set(account,Date.now()+86400000);
    }
    await pollMonitor(account);
    if (active.size >= 4) return;
    const due = db.prepare(`SELECT s.*,w.project FROM workflow_schedule s JOIN assessment_workflow w ON w.id=s.workflow
      JOIN project p ON p.id=w.project JOIN project_folder f ON f.id=w.folder
      WHERE p.account=? AND p.archived=0 AND COALESCE((SELECT mode FROM project_mode WHERE project=p.id),'Autonomous')='Autonomous' AND w.operation='inventory' AND f.location=s.location AND next_at<=?
      ORDER BY next_at LIMIT 1`).get(account,Date.now());
    if (!due) return;
    const check = authorize(account);
    const changed = db.prepare("UPDATE workflow_schedule SET next_at=? WHERE workflow=? AND next_at=?")
      .run(Date.now()+due.interval_ms,due.workflow,due.next_at);
    if (changed.changes) await startAssessment({account,id:due.project,workflow:due.workflow},check,true);
  }
  return {projects,tick, cancelAll() { for(const run of queue.keys())cancelQueued(run);for (const {controller} of [...active.values(),...monitors.values(),...edits.values(),...documentReads.values()]) controller.abort(); }};
}

module.exports = { registerWorkspace };

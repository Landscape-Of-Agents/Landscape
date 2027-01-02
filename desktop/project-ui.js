async function workspaceCall(name, data = {}) {
  const account = state.account;
  const revision = state.requestId;
  const value = await api.workspace(name, {...data, account});
  if (account !== state.account || revision !== state.requestId) throw new Error("Sign-in changed.");
  return value;
}

function action(panel, title, run, primary = false) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = primary ? "btn btn-primary" : "btn";
  button.textContent = title;
  button.onclick = async () => {
    button.disabled = true;
    try { await run(); } catch (error) { notify(error.message); }
    finally { button.disabled = false; }
  };
  panel.append(button);
  return button;
}

function line(panel, text, tag = "p") {
  const node = document.createElement(tag);
  node.textContent = text;
  panel.append(node);
  return node;
}

async function projectLibrary() {
  const dialog = toolDialog("Projects");
  const panel = dialog.querySelector("section");
  async function load() {
    const projects = await workspaceCall("projects");
    panel.replaceChildren();
    const search = document.createElement("input");
    search.className = "project-search";
    search.placeholder = "Search projects";
    search.setAttribute("aria-label","Search projects");
    panel.append(search);
    action(panel,"Create project",() => edit({}),true);
    const list = document.createElement("section");
    panel.append(list);
    function filter() {
      list.replaceChildren();
      for (const p of projects.filter(p => (p.name+" "+p.description).toLowerCase().includes(search.value.toLowerCase()))) {
        const row = line(list,"","div");
        row.className = "agent-row";
        line(row,p.name + (p.archived ? " (archived)" : ""),"strong");
        action(row,"Open",() => details(p.id));
      }
      if (!list.children.length) line(list,"No matching projects.");
    }
    search.oninput = filter;
    filter();
  }
  function edit(p) {
    panel.innerHTML = '<form class="project-form"><label>Name<input name="name" required maxlength="100"></label><label>Description<textarea name="description" maxlength="2000"></textarea></label><label>Project instructions<textarea name="instructions" maxlength="4000"></textarea></label><label>Approved project memory<textarea name="memory" maxlength="4000"></textarea></label><p>Project name, instructions and memory accompany each project chat message.</p><button class="btn btn-primary">Save project</button></form>';
    const form = panel.querySelector("form");
    for (const name of ["name","description","instructions","memory"]) form.elements[name].value = p[name] || "";
    form.onsubmit = async event => {
      event.preventDefault();
      try {
        const id = await workspaceCall("save",{...Object.fromEntries(new FormData(form)),id:p.id});
        if (state.project?.id === id) state.project = (await workspaceCall("details",{id})).project;
        await details(id);
      } catch (error) {notify(error.message);}
    };
    action(panel,"Back",load);
  }
  async function details(id) {
    const {project,folders,workflows} = await workspaceCall("details",{id});
    panel.replaceChildren();
    line(panel,project.name,"h3");
    if (project.description) line(panel,project.description);
    if (!project.archived) action(panel,"Start project task",async () => {
      dialog.close();
      await selectTask(null);
      state.project = project;
      const preferred=await api.defaultModel({account:state.account,project:id});
      if(preferred && state.setup.providers[preferred.provider]?.includes(preferred.model)){state.model=preferred.model;state.provider=preferred.provider;}
      renderWorkspace();
    },true);
    if (state.task && !project.archived) action(panel,"Move current conversation here",async () => {
      if (!window.confirm("Use this project context for future messages in the current conversation?")) return;
      await workspaceCall("move",{id,task:state.task});
      state.tasks = await api.tasks(state.account);
      dialog.close();
      await selectTask(state.task);
    });
    action(panel,"GitHub repositories",()=>githubProject(id));
    action(panel,"Preferred model",()=>modelPreference(id));
    action(panel,"Execution mode",()=>executionMode("project",id));
    action(panel,"Edit instructions and memory",() => edit(project));
    action(panel,"Duplicate configuration",async () => details(await workspaceCall("duplicate",{id})));
    action(panel,project.archived ? "Restore" : "Archive",async () => {
      await workspaceCall("archive",{id});
      if (state.project?.id === id) state.project = null;
      await details(id);
    });
    const rules = line(panel,"","details");
    line(rules,"Project tool permissions","summary");
    line(rules,"Choose which local operations can run. Crane checks still apply to governed resources.");
    for (const rule of await workspaceCall("permissions",{id})) {
      const label = line(rules,rule.label,"label");
      label.className = "agent-row";
      const select = document.createElement("select");
      for (const value of (rule.operation==="edit" ? ["Ask","Deny"] : ["Ask","Deny","Allow"])) select.add(new Option(value,value));
      select.value = rule.permission;
      label.append(select);
      select.onchange = async () => {
        select.disabled = true;
        try {
          await workspaceCall("setPermission",{id,operation:rule.operation,permission:select.value});
          if(rule.operation==="document" && select.value==="Deny" && state.project?.id===id && state.task) {
            state.attachments=await workspaceCall("attachments",{task:state.task});
            renderWorkspace();
          }
          await details(id);
        }
        catch(error) {select.value=rule.permission;select.disabled=false;notify(error.message);}
      };
    }
    line(panel,"Authorized folders","h3");
    async function run(data) {
      const outcome = await workspaceCall("run",{id,...data});
      if (!outcome) return;
      const {task,run} = outcome;
      dialog.close();
      state.tasks = await api.tasks(state.account);
      await selectTask(task);
      await activityView(run);
    }
    const monitors = await workspaceCall("monitors");
    for (const folder of folders) {
      line(panel,folder.location,"code");
      if (!project.archived) {
        const tools = line(panel,"","details");
        line(tools,"Inspect folder and run checks","summary");
        action(tools,"Inspect structure",() => run({folder:folder.id,operation:"inventory"}));
        action(tools,"Discover project context",() => run({folder:folder.id,operation:"discover"}));
        if (state.task && state.tasks.find(t=>t.id===state.task)?.project===id) action(tools,"Prepare edit from latest reply",async () => {
          await workspaceCall("proposeEdit",{task:state.task,id,folder:folder.id});dialog.close();await approvalCenter();
        });
        action(tools,"Read document",() => run({folder:folder.id,operation:"document"}));
        action(tools,"Verify last commit",() => run({folder:folder.id,operation:"verify"}));
        action(tools,"Create workflow",()=>editWorkflow(id,{folder:folder.id,name:"",steps:'["inventory"]'},()=>details(id)));
        action(tools,"Import workflow",async()=>{
          const imported=await workspaceCall("workflowImport",{id,folder:folder.id});
          if(imported)await editWorkflow(id,{folder:folder.id,name:imported.name,steps:JSON.stringify(imported.steps)},()=>details(id));
        });
        if (state.setup.isolatedEditPlatform) {
          for (const [operation,label] of [["rustTests","Run Rust tests"],["rustBuild","Build Rust project"],["nodeTests","Run npm tests"]]) {
            action(tools,label,()=>run({folder:folder.id,operation}));
          }
        }
        const watching = monitors.some(m=>m.folder===folder.id);
        action(tools,watching ? "Stop monitoring sessions" : "Monitor observable sessions",async () => {
          await workspaceCall("monitor",{id,folder:folder.id,enabled:!watching});await details(id);
        });
        action(tools,"Inspect agent adapters",() => run({folder:folder.id,operation:"adapters"}));
        action(tools,"Evidence sources",() => run({folder:folder.id,operation:"evidence"}));
        action(tools,"Project insights",() => run({folder:folder.id,operation:"insights"}));
        action(tools,"Assess staged Git changes",() => run({folder:folder.id,operation:"impact"}));
        action(tools,"Compare policy scope",() => run({folder:folder.id,operation:"validate"}));
        action(tools,"Inspect permissions",() => run({folder:folder.id,operation:"scope"}));
      }
      action(panel,"Disconnect folder",async () => {
        await workspaceCall("detach",{id,folder:folder.id});
        if(state.project?.id===id && state.task) {
          state.attachments=await workspaceCall("attachments",{task:state.task});
          renderWorkspace();
        }
        await details(id);
      });
    }
    if (!project.archived) action(panel,"Add folders",async () => {await workspaceCall("attach",{id}); await details(id);});
    if (workflows.length && !project.archived) {
      line(panel,"Saved workflows","h3");
      for (const item of workflows) {
        const row = line(panel,"","section");
        line(row,item.name,"strong");
        action(row,"Duplicate",async()=>{await workspaceCall("workflowCopy",{id,workflow:item.id});await details(id);});
        action(row,"Export",()=>workspaceCall("workflowExport",{id,workflow:item.id}));
        action(row,"Edit workflow",() => editWorkflow(id,item,() => details(id)));
        action(row,"Run now",() => run({workflow:item.id}));
        if (item.next_at) line(row,"Next inspection: " + new Date(item.next_at).toLocaleString());
        const schedule = async days => {await workspaceCall("schedule",{id,workflow:item.id,days});await details(id);};
        if (item.operation === "inventory" && (!item.steps || item.steps === '["inventory"]')) {
          if (item.next_at) action(row,"Disable schedule",() => schedule(0));
          else {action(row,"Schedule daily",() => schedule(1));action(row,"Schedule weekly",() => schedule(7));}
        }
        action(row,"Remove workflow",async () => {
          if (window.confirm("Remove this workflow and its schedule?")) {await workspaceCall("workflowRemove",{id,workflow:item.id});await details(id);}
        });
      }
    }
    line(panel,"Project conversations","h3");
    for (const t of state.tasks.filter(t => t.project === id)) action(panel,t.title,() => {dialog.close();return selectTask(t.id);});
    action(panel,"Delete project",async () => {
      const deleted=await workspaceCall("delete",{id});
      if(!deleted)return;
      if(state.project?.id===id) {
        state.project=null;
        state.attachments=[];
        state.tasks=await api.tasks(state.account);
        renderWorkspace();
      }
      await load();
    });
    action(panel,"Export configuration",() => workspaceCall("projectExport",{id}));
    action(panel,"All projects",load);
  }
  try { await load(); } catch (error) {dialog.close();notify(error.message);}
}

async function attachProjectDocument() {
  const project=state.project;
  if(!project)throw new Error("Open a project conversation before attaching a document.");
  const {folders}=await workspaceCall("details",{id:project.id});
  const dialog=toolDialog("Attach a project document"),panel=dialog.querySelector("section");
  line(panel,"Choose a connected folder, then select one text document. Crane checks read access before Landscape saves a local snapshot.");
  line(panel,"The document will be included in future messages to "+state.provider+". Remove it from the composer to stop including it.");
  if(!folders.length)line(panel,"Connect a project folder before attaching a document.");
  for(const folder of folders)action(panel,"Choose document in "+folder.location,async()=>{
    const active=state.tasks.find(task=>Number(task.id)===Number(state.task));
    const task=active?.project===project.id ? state.task : null;
    const result=await workspaceCall("attachDocument",{id:project.id,folder:folder.id,task});
    if(!result)return;
    dialog.close();
    state.tasks=await api.tasks(state.account);
    await selectTask(result.task);
    notify(result.filename+" attached. Future requests will include it.","success");
  });
}

async function activityView(selected) {
  const dialog = toolDialog("Activity");
  const panel = dialog.querySelector("section");
  const filters={project:"",agent:"",model:"",status:"",tool:"",type:"",days:"0"};
  async function load() {
    const [runs,chats,monitors,schedules,projects,agents] = await Promise.all([
      workspaceCall("activity"),workspaceCall("chats"),workspaceCall("monitors"),workspaceCall("schedules"),workspaceCall("projects"),api.agents(state.account)
    ]);
    panel.replaceChildren();
    action(panel,"Daily summary",()=>activitySummary(1));
    action(panel,"Weekly summary",()=>activitySummary(7));
    const filterPanel=line(panel,"","div");
    filterPanel.className="activity-filters";
    function addFilter(key,title,options) {
      const label=document.createElement("label");
      label.textContent=title;
      const select=document.createElement("select");
      select.setAttribute("aria-label",title);
      select.add(new Option("All",""));
      for(const [value,name] of options)select.add(new Option(name,String(value)));
      select.value=filters[key];
      select.onchange=()=>{filters[key]=select.value;render();};
      label.append(select);filterPanel.append(label);
    }
    addFilter("project","Project",projects.map(item=>[item.id,item.name]));
    addFilter("agent","Agent",agents.map(item=>[item.id,item.name]));
    addFilter("model","Model",[...new Set(chats.map(item=>item.model))].filter(Boolean).map(model=>[model,model]));
    addFilter("status","Status",[...new Set([...runs,...chats].map(item=>item.status).concat(monitors.map(item=>item.error?"Error":item.observed?"Observed":"Waiting"),schedules.map(()=>"Scheduled")))].filter(Boolean).sort().map(status=>[status,status]));
    const toolNames=[...new Set([...runs.map(item=>item.operation),...monitors.map(()=>"sessions"),...schedules.map(()=>"schedule")])];
    addFilter("tool","Tool",toolNames.map(tool=>[tool,({scope:"Crane permissions",validate:"Policy scope",impact:"Staged Git changes",verify:"Commit verification",inventory:"Project structure",discover:"Project discovery",document:"Document read",sessions:"Session monitoring",schedule:"Scheduled workflow"}[tool]||tool)]));
    addFilter("type","Event type",[["chat","Conversation"],["tool","Project operation"],["monitor","Session monitoring"],["schedule","Scheduled workflow"]]);
    addFilter("days","Date range",[["1","Past / next 24 hours"],["7","Past / next 7 days"],["30","Past / next 30 days"]]);
    const items=line(panel,"","section");
    const matching=(item,type,tool)=> {
      if(filters.project && String(item.project)!==filters.project)return false;
      if(filters.agent && String(item.agent)!==filters.agent)return false;
      if(filters.model && item.model!==filters.model)return false;
      if(filters.status && item.status!==filters.status)return false;
      if(filters.tool && tool!==filters.tool)return false;
      if(filters.type && type!==filters.type)return false;
      if(filters.days!=="0") {
        const stamp=item.created||item.observed||item.next_at;
        const time=typeof stamp==="number" ? stamp : stamp ? Date.parse(String(stamp).replace(" ","T")+"Z") : NaN;
        const now=Date.now(),limit=Number(filters.days)*86400000;
        if(!Number.isFinite(time) || (item.next_at!=null ? Math.abs(time-now)>limit : time>now || now-time>limit))return false;
      }
      return true;
    };
    function render() {
      items.replaceChildren();
      let shown=0;
      for (const m of monitors) {
        const observation={...m,status:m.error?"Error":m.observed?"Observed":"Waiting"};
        if(!matching(observation,"monitor","sessions"))continue;
        shown++;
        const item = line(items,"","details");
        line(item,m.name+" ? Observable sessions","summary");
        line(item,m.location);
        line(item,m.observed ? "Last checked "+m.observed+" UTC" : "Waiting for the first inspection.");
        line(item,m.error || m.report || "No observations yet.","pre");
        action(item,"Stop monitoring",async () => {await workspaceCall("monitor",{id:m.project,folder:m.folder,enabled:false});await load();});
      }
      for (const chat of chats) {
        if(!matching(chat,"chat","chat"))continue;
        shown++;
        const row = line(items,"","div");
        row.className = "agent-row";
        line(row,chat.title + " ? " + chat.model + " ? " + chat.status);
        line(row,[chat.project_name,chat.agent_name].filter(Boolean).join(" · "));
        action(row,"Open",() => {dialog.close();return selectTask(chat.task);});
        if (chat.status === "Running") action(row,"Cancel",() => api.cancelChat({account:state.account,task:chat.task}));
      }
      for(const schedule of schedules) {
        const item={...schedule,status:"Scheduled"};
        if(!matching(item,"schedule","schedule"))continue;
        shown++;
        const row=line(items,"","div");
        row.className="agent-row";
        line(row,schedule.name+" · Scheduled");
        line(row,schedule.project_name+" · "+(schedule.interval_ms===86400000?"Daily":"Weekly")+" · Next "+new Date(schedule.next_at).toLocaleString()+" · "+schedule.location);
        action(row,"Disable schedule",async()=>{await workspaceCall("schedule",{id:schedule.project,workflow:schedule.workflow,days:0});await load();});
      }
      for (const run of runs) {
        if(!matching(run,"tool",run.operation))continue;
        shown++;
        const item = document.createElement("details");
        item.open = run.id === selected;
        items.append(item);
        line(item,({scope:"Crane permissions",validate:"Policy scope comparison",impact:"Staged Git changes",verify:"Last commit verification",evidence:"Evidence sources",insights:"Project insights",adapters:"Agent adapters",document:"Document read",inventory:"Project structure",discover:"Project discovery"}[run.operation] || run.operation) + " · " + run.status,"summary");
        line(item,(run.project_name||"Project")+(run.agent_name?" · "+run.agent_name:"")+" · "+run.created+" UTC · "+run.folder);
        line(item,run.result || (run.status === "Waiting for approval" ? "Awaiting your decision." : "Inspection in progress."),"pre");
        action(item,"Inspect step results",async () => {
          const steps = await workspaceCall("steps",{run:run.id});
          const view = toolDialog("Step results").querySelector("section");
          if (!steps.length) line(view,"No recorded steps for this assessment.");
          for (const s of steps) {line(view,(s.position+1)+". "+s.operation+" ? "+s.status,"strong");line(view,s.result,"pre");}
        });
        action(item,"Open task",() => {dialog.close();return selectTask(run.task);});
        if (run.status === "Waiting for approval") action(item,"Review request",() => {dialog.close();return approvalCenter();});
        if (["Running","Queued"].includes(run.status)) action(item,"Cancel",async () => {await workspaceCall("cancel",{run:run.id});await load();});
        if (run.status === "Completed" && run.project) {
          if (run.operation !== "document") action(item,"Save as workflow",async () => {
            const form = document.createElement("form");
            form.innerHTML = '<label>Workflow name <input name="name" required maxlength="100"></label><button class="btn">Save</button>';
            item.append(form);
            form.elements.name.focus();
            form.onsubmit = async event => {
              event.preventDefault();
              try {await workspaceCall("workflow",{run:run.id,name:form.elements.name.value});form.remove();notify("Saved to project workflows.","success");}
              catch(error){notify(error.message);}
            };
          });
          action(item,"Export report",() => workspaceCall("export",{run:run.id}));
          if (run.operation === "inventory") action(item,"Add result to project memory",async () => {
            const {project} = await workspaceCall("details",{id:run.project});
            if (!window.confirm("Include this structure report in future messages to the project model?")) return;
            await workspaceCall("save",{...project,memory:[project.memory,run.result].filter(Boolean).join("\n")});
            if (state.project?.id === project.id) state.project = (await workspaceCall("details",{id:project.id})).project;
            notify("Project memory updated.","success");
          });
          action(item,"Copy report",() => navigator.clipboard.writeText(run.result));
        }
      }
      if(!shown)line(items,"No activity matches those filters.");
    }
    render();
  }
  const update = () => load().catch(error => notify(error.message));
  document.addEventListener("assessment-update",update);
  dialog.addEventListener("close",() => document.removeEventListener("assessment-update",update),{once:true});
  await update();
}

async function approvalCenter() {
  const dialog = toolDialog("Approvals");
  const panel = dialog.querySelector("section");
  async function refresh() {
    const [requests,edits] = await Promise.all([workspaceCall("approvals"),workspaceCall("edits")]);
    panel.replaceChildren();
    for (const e of edits) {
      const entry = line(panel,"","details");
      line(entry,e.filename+" ? "+e.status,"summary");
      line(entry,e.folder);
      line(entry,"Proposed changes","strong");line(entry,e.diff,"pre");
      action(entry,"Export patch",()=>workspaceCall("exportPatch",{proposal:e.id}));
      if(e.result)line(entry,e.result,"pre");
      if(e.status==="Waiting for approval") {
        if(state.setup.isolatedEditPlatform) action(entry,"Apply once",async()=>{try{await workspaceCall("reviewEdit",{proposal:e.id,choice:"approve"});}finally{await refresh();}});
        else line(entry,"Applying edits requires a Linux Crane isolated worker.");
        action(entry,"Deny",async()=>{await workspaceCall("reviewEdit",{proposal:e.id,choice:"deny"});await refresh();});
      }
    }
    if (!requests.length && !edits.length) line(panel,"Project tool requests and their decisions will appear here.");
    for (const req of requests) {
      const entry = line(panel,"","details");
      entry.open = req.status === "Waiting for approval";
      line(entry,(req.project || "Deleted project") + " ? " + req.operation + " ? " + (req.decision || req.status),"summary");
      line(entry,req.explanation,"pre");
      if (req.decided) line(entry,req.decided + " UTC");
      if (entry.open) {
        for (const [label,choice] of [["Approve once","approve"],["Deny","deny"]]) {
          action(entry,label,async () => {await workspaceCall("decision",{run:req.id,choice});await refresh();});
        }
      }
      action(entry,"Open task",async () => {dialog.close();await selectTask(req.task);});
    }
  }
  try { await refresh(); } catch(error) {dialog.close();notify(error.message);}
}

function commandPalette() {
  if (!state.account || document.querySelector("dialog[open]")) return;
  const dialog = toolDialog("Find a command or task");
  const panel = dialog.querySelector("section");
  panel.innerHTML = '<input class="project-search" aria-label="Search commands and tasks" placeholder="Search commands and tasks"><div></div>';
  const input = panel.querySelector("input"), list = panel.querySelector("div");
  const branch = async () => {
    const id = await workspaceCall("branch",{task:state.task});
    state.tasks = await api.tasks(state.account);
    await selectTask(id);
  };
  const commands = [...(state.task ? [["Branch current conversation",branch],["Task execution mode",()=>executionMode("task",state.task)]] : []),["Temporary conversation",temporaryChat],["New task",() => selectTask(null)],["Projects",projectLibrary],["Agents",openAgents],
    ["Local teams",teamLibrary],["Memory",memoryLibrary],["Approvals",approvalCenter],["Activity",activityView],["Connections",() => openProfile("integrations")],["Settings",() => openProfile("profile")],
    ...state.tasks.map(t => [t.title,() => selectTask(t.id)])];
  function filter() {
    list.replaceChildren();
    for (const [name,callback] of commands.filter(([name])=>name.toLowerCase().includes(input.value.toLowerCase())).slice(0,50)) {
      action(list,name,() => {dialog.close();return callback();});
    }
  }
  input.oninput = filter;
  input.onkeydown = event => {if(event.key === "Enter") list.querySelector("button")?.click();};
  filter();
  input.focus();
}

document.addEventListener("keydown",event => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {event.preventDefault();commandPalette();}
});
async function memoryLibrary() {
  const dialog = toolDialog("Memory");
  const panel = dialog.querySelector("section");
  async function edit(note = {}, suggestion = false) {
    const [projects, agents] = await Promise.all([workspaceCall("projects"),api.agents(state.account)]);
    if (!dialog.open) return;
    panel.innerHTML = '<form class="project-form"><label>Scope<select name="scope"></select></label><label>Title<input name="title" maxlength="120" required></label><label>Note<textarea name="body" rows="5" maxlength="4000" required></textarea></label><label>Expiry (optional)<input type="date" name="expires"></label><label><input type="checkbox" name="pinned"> Pin for relevant conversations</label><button class="btn btn-primary">Save memory</button></form>';
    const form = panel.querySelector("form"), fields = form.elements;
    const options = [["personal",null,"Personal"],...projects.map(p=>["project",p.id,"Project · "+p.name]),
      ...agents.map(a=>["agent",a.id,"Agent · "+a.name]),...state.tasks.map(t=>["task",t.id,"Task · "+t.title])];
    for (const [scope,id,label] of options) fields.scope.add(new Option(label,JSON.stringify([scope,id])));
    const scope = note.scope || (state.task ? "task" : "personal");
    fields.scope.value = JSON.stringify([scope,note[scope] || (scope === "task" ? state.task : null)]);
    fields.scope.disabled = Boolean(note.id);
    fields.title.value = note.title || "";
    fields.body.value = note.body || "";
    fields.pinned.checked = Boolean(note.pinned);
    if (note.expires) fields.expires.value = new Date(note.expires).toISOString().slice(0,10);
    form.onsubmit = async event => {
      event.preventDefault();
      const [scope,target] = JSON.parse(fields.scope.value);
      try {
        await workspaceCall("noteSave",{id:note.id,scope,target,title:fields.title.value,body:fields.body.value,pinned:fields.pinned.checked,
          expires:fields.expires.value ? Date.parse(fields.expires.value+"T23:59:59Z") : null,sourceTask:suggestion ? state.task : null});
        await load();
      } catch(error) {notify(error.message);}
    };
    action(panel,"Back",load);
  }
  async function load() {
    const notes = await workspaceCall("notes");
    panel.replaceChildren();
    const input = document.createElement("input");
    input.className = "project-search";
    input.placeholder = "Search memory";
    input.setAttribute("aria-label","Search memory");
    panel.append(input);
    action(panel,"Add memory",() => edit(),true);
    const reply = state.messages.findLast(m => m.role === "assistant");
    if (reply && state.task) action(panel,"Review latest reply as a memory",() => edit({body:reply.body.slice(0,4000)},true));
    const list = line(panel,"","section");
    function filter() {
      list.replaceChildren();
      for (const n of notes.filter(n=>(n.title+" "+n.body).toLowerCase().includes(input.value.toLowerCase()))) {
        const item = line(list,"","details");
        line(item,(n.pinned ? "Pinned · " : "")+n.title+" · "+n.scope,"summary");
        line(item,n.body,"pre");
        line(item,n.source+" · "+n.updated+" UTC"+(n.expires ? " · expires "+new Date(n.expires).toLocaleDateString() : ""));
        action(item,"Edit",() => edit(n));
        action(item,"Delete",async () => {if(window.confirm("Delete this memory?")) {await workspaceCall("noteRemove",{id:n.id});await load();}});
      }
      if (!list.children.length) line(list,"No matching notes.");
    }
    filter();
    input.oninput = filter;
  }
  try {await load();} catch(error) {dialog.close();notify(error.message);}
}

async function requestContexts() {
  const contexts = await workspaceCall("contexts",{task:state.task});
  const panel = toolDialog("Model request history").querySelector("section");
  if (!contexts.length) line(panel,"Context history is available for new model requests.");
  for (const context of contexts) {
    const entry = line(panel,"","details");
    line(entry,context.created+" UTC · "+context.provider+" · "+context.model,"summary");
    const sources = JSON.parse(context.sources || "[]");
    if (sources.length) line(entry,"Instructions and approved memory sent with this request","strong");
    else if (context.instructions) {
      line(entry,"Recorded context · source details unavailable for this older request","strong");
      line(entry,context.instructions,"pre");
    } else line(entry,"No additional instructions or saved memory were sent.","strong");
    for (const source of sources) {
      const detail = line(entry,"","details");
      const scope = source.scope ? " · "+source.scope+(source.target ? " #"+source.target : "") : "";
      line(detail,source.label+scope+(source.source ? " · "+source.source : ""),"summary");
      line(detail,source.content,"pre");
    }
    line(entry,"Separate file attachments: none. Prior message content appears below when included in conversation history.");
    const ids = new Set(JSON.parse(context.message_ids));
    for (const message of state.messages.filter(m=>ids.has(m.id))) line(entry,message.role+" · "+message.body,"pre");
  }
}

async function editWorkflow(project,item,refresh) {
  const [rules,versions] = await Promise.all([workspaceCall("permissions",{id:project}),item.id ? workspaceCall("workflowVersions",{id:project,workflow:item.id}) : []]);
  const dialog = toolDialog("Edit workflow");
  const panel = dialog.querySelector("section");
  const available = rules.filter(r=>!["document","edit"].includes(r.operation));
  let steps = item.steps ? JSON.parse(item.steps) : [item.operation];
  panel.innerHTML = '<label class="field">Workflow name<input maxlength="100" required></label><section></section>';
  const name = panel.querySelector("input"), list = panel.querySelector("section");
  name.value = item.name;
  function render() {
    list.replaceChildren();
    steps.forEach((step,index) => {
      const row = line(list,"","div");
      row.className = "agent-row";
      const select = document.createElement("select");
      select.setAttribute("aria-label","Step "+(index+1));
      for (const option of available) select.add(new Option(option.label,option.operation));
      select.value = step;
      select.onchange = () => {steps[index] = select.value;};
      row.append(select);
      if(index) action(row,"Move up",() => {[steps[index-1],steps[index]]=[steps[index],steps[index-1]];render();});
      if(steps.length>1) action(row,"Remove",() => {steps.splice(index,1);render();});
    });
  }
  action(panel,"Add step",() => {if(steps.length<12){steps.push("inventory");render();}});
  if (versions.length) {
    const history = line(panel,"","details");
    line(history,"Previous versions","summary");
    for (const v of versions) action(history,v.name+" ? "+v.created+" UTC",() => {name.value=v.name;steps=JSON.parse(v.steps);render();});
  }
  line(panel,"Saving a version clears its schedule. The next execution uses the new step order.");
  action(panel,"Save version",async () => {
    await workspaceCall(item.id ? "workflowEdit" : "workflowCreate",{id:project,folder:item.folder,workflow:item.id,name:name.value,steps});
    dialog.close();await refresh();
  },true);
  render();
}

function temporaryChat() {
  const account = state.account, id = crypto.randomUUID();
  const dialog = toolDialog("Temporary conversation");
  const panel = dialog.querySelector("section");
  line(panel,"Messages go to the selected provider. Landscape discards this conversation when you close it.");
  const provider = document.createElement("select"), model = document.createElement("select");
  provider.setAttribute("aria-label","Provider");model.setAttribute("aria-label","Model");
  for (const name of ["Gemini","ChatGPT","Claude","Ollama"]) if (state.setup.providers[name]?.length) provider.add(new Option(name));
  const populate = () => model.replaceChildren(...state.setup.providers[provider.value].map(m=>new Option(m)));
  populate();provider.onchange=populate;
  panel.append(provider,model);
  const transcript = line(panel,"","section"), history = [];
  const form = document.createElement("form");
  form.className="project-form";
  form.innerHTML='<label>Message<textarea name="body" required maxlength="20000"></textarea></label><button class="btn btn-primary">Send privately</button>';
  panel.append(form);
  form.onsubmit = async event => {
    event.preventDefault();
    const body = form.elements.body.value.trim();
    if (!body || form.elements.body.disabled) return;
    const message = {role:"user",body};
    form.elements.body.disabled = true;
    provider.disabled = model.disabled = true;
    try {
      const answer = await api.privateChat({account,id,provider:provider.value,model:model.value,history:[...history,message]});
      if (!dialog.open || state.account !== account) return;
      history.push(message,{role:"assistant",body:answer});
      line(transcript,body,"strong");line(transcript,answer,"pre");form.elements.body.value="";
    } catch(error) {if(dialog.open) notify(error.message);}
    finally {
      form.elements.body.disabled=false;
      provider.disabled=model.disabled=history.length>0;
      if(dialog.open)form.elements.body.focus();
    }
  };
  dialog.addEventListener("close",()=>{history.length=0;api.endPrivate({account,id}).catch(()=>{});},{once:true});
}

async function executionMode(kind,id) {
  const info=await workspaceCall("mode",{kind,id});
  const dialog=toolDialog("Execution mode"),panel=dialog.querySelector("section");
  line(panel,"Current setting: "+info.mode+". Effective mode: "+info.effective+".");
  for(const [mode,meaning] of [["Chat","Conversation only"],["Read","Inspect authorized resources"],["Assist","Review and approve changes"],["Autonomous","Permit explicitly authorized recurring work"],["Inherit","Use the containing workspace limits"]]) {
    action(panel,mode+" ? "+meaning,async()=>{await workspaceCall("setMode",{kind,id,mode});dialog.close();});
  }
}

async function activitySummary(days) {
  const data=await workspaceCall("summary",{days});
  const view=toolDialog(days===7 ? "Last seven days" : "Last 24 hours").querySelector("section");
  line(view,"Model requests","h3");
  if (!data.chats.length)line(view,"No recorded requests.");
  for(const r of data.chats)line(view,r.model+" ? "+r.status+" ? "+r.count);
  line(view,"Project checks","h3");
  if(!data.tools.length)line(view,"No recorded checks.");
  for(const r of data.tools)line(view,r.operation+" ? "+r.status+" ? "+r.count);
  line(view,data.usage.coverage ? data.usage.input+" input tokens and "+data.usage.output+" output tokens reported across "+data.usage.coverage+" requests." : "No provider token measurements recorded.");
}

async function historySettings() {
  const prefs=await workspaceCall("preferences");
  const panel=toolDialog("Task history").querySelector("section");
  const label=line(panel,"Retention","label");
  const select=document.createElement("select");
  for(const days of [0,30,90,365])select.add(new Option(days?days+" days":"Keep until I delete",String(days)));
  select.value=String(prefs.retention);label.append(select);
  async function reload() {
    state.tasks=await api.tasks(state.account);
    if(state.task && !state.tasks.some(t=>t.id===state.task))await selectTask(null);
    else refreshTaskList();
    select.value=String((await workspaceCall("preferences")).retention);
  }
  action(panel,"Save retention",async()=>{await workspaceCall("retention",{days:Number(select.value)});await reload();});
  action(panel,"Clear task history",async()=>{const count=await workspaceCall("clearHistory");await reload();notify(count+" conversations cleared.");});
}

async function modelPreference(project) {
  const account=state.account;
  const preferred=await api.defaultModel({account,project});
  if(account!==state.account)return;
  const dialog=toolDialog(project?"Project model":"Default model"),panel=dialog.querySelector("section");
  const select=document.createElement("select");
  select.setAttribute("aria-label","Provider and model");
  for(const provider of ["Gemini","ChatGPT","Claude","Ollama"]) for(const model of state.setup.providers[provider]||[]) {
    select.add(new Option(provider+" ? "+model,JSON.stringify([provider,model])));
  }
  if(preferred?.provider)select.value=JSON.stringify([preferred.provider,preferred.model]);
  panel.append(select);
  action(panel,"Save",async()=>{
    const [provider,model]=JSON.parse(select.value);
    await api.defaultModel({account,project,provider,model,save:true});
    if(account===state.account && !state.task && (!project || project===state.project?.id)) {state.model=model;state.provider=provider;renderWorkspace();}
    dialog.close();
  },true);
}

async function githubProject(id) {
  const account=state.account;
  const dialog=toolDialog("GitHub repositories"),panel=dialog.querySelector("section");
  async function call(action,data={}) {
    const result=await api.github({account,id,action,...data});
    if(account!==state.account || !dialog.open)throw new Error("Project closed.");
    return result;
  }
  async function page(name,number=null,index=1) {
    const rows=await call("pulls",{name,number,page:index});
    panel.replaceChildren();
    line(panel,name+(number?" ? #"+number:" ? Open pull requests"),"strong");
    for(const r of rows) {
      if(!number)action(panel,"#"+r.number+" "+r.title,()=>page(name,r.number));
      else {
        const detail=line(panel,"","details");
        line(detail,r.filename+" ? "+r.status+" ? +"+r.additions+" / -"+r.deletions,"summary");
        line(detail,r.patch||"GitHub returned no patch for this file.","pre");
      }
    }
    if(!rows.length)line(panel,"No more results.");
    if(index>1)action(panel,"Previous page",()=>page(name,number,index-1));
    if(rows.length===30)action(panel,"Next page",()=>page(name,number,index+1));
    action(panel,"Back",number?()=>page(name):load);
  }
  async function load(){
    const repos=await call("list");
    panel.replaceChildren();
    const input=document.createElement("input");input.placeholder="owner/repository";input.setAttribute("aria-label","GitHub repository");
    panel.append(input);action(panel,"Connect repository",async()=>{await call("attach",{name:input.value.trim()});await load();});
    for(const r of repos){line(panel,r.name,"h3");action(panel,"Open pull requests",()=>page(r.name));action(panel,"Disconnect",async()=>{await call("remove",{name:r.name});await load();});}
  }
  try {await load();}catch(error){notify(error.message);}
}

async function teamLibrary() {
  const dialog=toolDialog("Teams on this device"),panel=dialog.querySelector("section");
  async function load() {
    const rows=await workspaceCall("teams");
    panel.replaceChildren();
    line(panel,"Invite another Landscape account on this computer to share reviewed agent templates.");
    const field=document.createElement("input");field.placeholder="Team name";field.setAttribute("aria-label","Team name");panel.append(field);
    action(panel,"Create team",async()=>{await workspaceCall("teamCreate",{name:field.value});await load();});
    for(const t of rows){
      line(panel,t.name+" ? "+(t.accepted?t.role:"Invitation"),"h3");
      if(t.accepted)action(panel,"Open workspace",()=>open(t));
      else action(panel,"Accept invitation",async()=>{await workspaceCall("teamMember",{team:t.id,change:"accept"});await open(t);});
      if(t.role!=="Owner")action(panel,t.accepted?"Leave team":"Decline invitation",async()=>{if(window.confirm("Remove your membership in "+t.name+"?")){await workspaceCall("teamMember",{team:t.id,change:"leave"});await load();}});
    }
  }
  async function open(t) {
    const d=await workspaceCall("teamDetails",{team:t.id});
    panel.replaceChildren();line(panel,t.name,"h3");
    if(d.role!=="Member"){
      const input=document.createElement("input");input.placeholder="Local login name or verified email";input.setAttribute("aria-label","Invite an account");panel.append(input);
      action(panel,"Invite",async()=>{await workspaceCall("teamInvite",{team:t.id,identity:input.value.trim()});await open(t);});
    }
    const members=line(panel,"","details");line(members,"Members","summary");
    for(const m of d.members){
      line(members,m.name+" ? "+m.role+(m.accepted?"":" (invited)"));
      if(d.role==="Owner" && m.role!=="Owner"){
        const change=async value=>{await workspaceCall("teamMember",{team:t.id,target:m.id,change:value});await open(t);};
        if(m.accepted) action(members,m.role==="Member"?"Make admin":"Make member",()=>change(m.role==="Member"?"Admin":"Member"));
        action(members,"Remove member",async()=>{if(window.confirm("Remove "+m.name+" from this team?"))await change("remove");});
      }
    }
    const agents=await api.agents(state.account);
    if(!dialog.open)return;
    const select=document.createElement("select");select.setAttribute("aria-label","Personal agent to share");
    for(const a of agents)select.add(new Option(a.name,String(a.id)));
    if(agents.length){panel.append(select);action(panel,"Share template",async()=>{await workspaceCall("teamShare",{team:t.id,id:Number(select.value)});await open(t);});}
    line(panel,"Shared agent templates","h3");
    for(const a of d.templates){
      const detail=line(panel,"","details");line(detail,a.name+" ? "+a.model,"summary");line(detail,a.instructions,"pre");
      action(detail,"Review personal copy",()=>editAgent(panel,dialog,{name:a.name,instructions:a.instructions,provider:a.provider,model:a.model}));
    }
    action(panel,"All teams",load);
  }
  try {await load();}catch(error){dialog.close();notify(error.message);}
}

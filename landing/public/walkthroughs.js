// Guided illustrations of local Crane decisions and reported DataSea views.
// All values are fixed examples. These screens never run commands or change a repo.
// Coordinates use the monitor's 16:10 aspect ratio, including on phones.
const ink = "#f6f6f7", muted = "#b1b1bb", line = "#44444c";
const tones = {ok:"#92e7b2", bad:"#ff9999", warn:ink, idle:muted};
const group = (id, body, opacity=1) => `<g data-key="${id}" opacity="${opacity}">${body}</g>`;
const rect = (x,y,w,h,r=14,fill="#1e1e23",stroke=line) =>
  `<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}" stroke="${stroke}" stroke-width="2"/>`;
const label = (x,y,value,size=25,color=ink,weight=500,anchor="start") =>
  `<text x="${x}" y="${y}" fill="${color}" font-size="${size}" font-weight="${weight}" text-anchor="${anchor}">${value}</text>`;
const center = (x,y,value,size,color,weight) => label(x,y,value,size,color,weight,"middle");
const dot = (x,y,r=6,fill=ink) => `<circle cx="${x}" cy="${y}" r="${r}" fill="${fill}"/>`;
const path = (d,color=line,width=3) => `<path d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linejoin="round" stroke-linecap="round"/>`;
const badge = (x,y,w,value,tone="idle") =>
  rect(x,y,w,44,22,"#101013",tones[tone]) + center(x+w/2,y+30,value,22,tones[tone],600);
const tick = (x,y,color=tones.ok) => path(`M${x-10} ${y}l7 7 14-16`,color,4);
const cross = (x,y) => path(`M${x-8} ${y-8}l16 16m0-16l-16 16`,tones.bad,4);
const wire = (id,d) => group(id,path(d,"#595960",4));
const rule = (id,x,y,w,title,detail) => group(id,
  rect(x,y,w,96) + label(x+18,y+40,title,26,ink,600) + label(x+18,y+74,detail,22,muted));
const icons = {
  workspace:"M2 7h32v23H2z M8 14l5 5-5 5 M18 24h9",
  bricks:"M2 12h32v12H2z M9 12V7h6v5m6 0V7h6v5M6 24v9h24v-9",
  zones:"M2 7h13l5 6h14v18H2z M2 17h32",
  flows:"M6 6v24M6 22q0-8 9-8h9l-5-5m5 5-5 5M6 30h24",
  network:"M18 4l15 26H3zM18 4v17L3 30m15-9 15 9",
  sessions:"M18 2 32 8v10q-2 10-14 16Q6 28 4 18V8zM11 17l5 5 9-10",
  report:"M3 3h29v31H3zM10 12h15M10 19h15M10 26h9",
};

// One decision per flyover stop. The camera clock drives the sequence so
// jumping to another stop also stops all motion in the old illustration.
export function preview(host,id,description) {
  const stage=(i,body)=>group(i,body,0);
  const chip=(x,w,title)=>rect(x,19,w,62,12)+center(x+w/2,59,title,26);
  const views={
    bricks:()=>label(0,36,"Tool calls",25,muted)+label(0,81,"50 / 50",31,ink,600)+
      Array.from({length:25},(_,i)=>rect(150+11*i,25,8,50,3,tones.ok,"none")).join("")+
      stage(0,path("M445 50h35",tones.bad))+stage(1,cross(502,50)+label(529,60,"51",30,tones.bad,600)),
    zones:()=>chip(2,146,"VS Code")+path("M148 50H192m-10-9 10 9-10 9M359 50H398m-10-9 10 9-10 9")+
      stage(0,chip(195,164,"Checkout"))+
      stage(1,rect(401,19,196,62,12,"#25181b",tones.bad)+center(499,59,"Action report",26,tones.bad)),
    network:()=>chip(2,192,"Reviewer")+chip(428,169,"Tester")+
      path("M194 50h210m-12 -10 12 10-12 10")+
      stage(0,path("M194 50h92",tones.bad,4))+stage(1,cross(308,50)),
    sessions:()=>path("M17 13v63h34M17 24h34",muted)+
      label(68,33,"src/tickets/",26)+label(68,85,"src/escalation/",26)+
      stage(0,tick(405,24)+label(435,33,"In scope",25,tones.ok))+
      stage(1,cross(405,76)+label(435,85,"Outside",25,tones.bad)),
    flows:()=>chip(2,146,"price")+path("M148 50h80V24h70")+label(316,33,"fee",26,muted)+
      stage(0,path("M228 50v26h70",ink))+stage(1,label(316,85,"+ promo_discount",26,ink,600)),
    report:()=>rect(2,13,265,74,12)+rect(285,13,312,74,12)+
      label(66,59,"2 / 2 tests",27)+label(346,59,"5 / 5 checks",27)+
      stage(0,tick(36,50))+stage(1,tick(320,50)),
  };
  host.setAttribute("aria-label",description);
  host.innerHTML=`<svg viewBox="0 0 600 100">${views[id]()}</svg>`;
  const stages=host.querySelectorAll("g[data-key]");
  return t=>stages.forEach((node,i)=>{
    node.setAttribute("opacity",Math.max(0,Math.min(1,t*2-i)));
  });
}

function board(s,id,title,tag,content,initial) {
  const root=s.dashboard(`<svg viewBox="0 0 900 562.5" xmlns="http://www.w3.org/2000/svg">
    ${rect(0,0,900,563,0,"#101013","none")}
    <g transform="translate(31,21)">${id==="vscode"?vscodeMark:path(icons[id],ink,2.7)}</g>
    ${label(86,49,title,29,ink,600)}${group("tag",label(868,48,tag,23,muted,500,"end"))}
    ${path("M0 78H900",line,1.5)}
    ${content}
    ${rect(0,475,900,88,0,"#1a1a1f","none")}${path("M0 475H900",line,1.5)}
    ${group("status",dot(40,518,8,muted)+label(65,528,initial,26))}
  </svg>`);
  const el=key=>root.querySelector(`[data-key="${key}"]`);
  function focus(key) {
    const b=el(key).getBBox();
    s.aim((b.x+b.width/2)/900,(b.y+b.height/2)/562.5);
  }
  function text(key,value,tone="idle") {
    const node=el(key).querySelector("text:last-of-type");
    node.textContent=value;
    node.setAttribute("fill",tones[tone]);
  }
  function mark(key,tone,value) {
    const box=el(key).querySelector("rect");
    if(box) {
      box.setAttribute("stroke",tones[tone]);
      box.setAttribute("fill",tone==="ok"?"#172a20":tone==="bad"?"#331d20":"#23232a");
    }
    if(value!==undefined) text(key,value,tone);
    focus(key);
  }
  function status(value,tone="idle") {
    text("status",value,tone);
    el("status").querySelector("circle").setAttribute("fill",tones[tone]);
  }
  async function reveal(key) {
    focus(key);
    await s.animate(.52,t=>el(key).setAttribute("opacity",t));
  }
  async function trace(key,tone="ok",reverse=false,until=1) {
    const track=el(key).querySelector("path"), length=track.getTotalLength();
    const trail=track.cloneNode(), pulse=document.createElementNS(track.namespaceURI,"circle");
    trail.setAttribute("stroke",tones[tone]);
    trail.setAttribute("stroke-width",5);
    trail.setAttribute("stroke-dasharray",length+" "+length);
    pulse.setAttribute("r",9);
    pulse.setAttribute("fill",tones[tone]);
    track.parentNode.append(trail,pulse);
    await s.animate(1.15,t=>{
      const amount=t*until, p=track.getPointAtLength(length*(reverse?1-amount:amount));
      trail.setAttribute("stroke-dashoffset",(reverse?-1:1)*length*(1-amount));
      pulse.setAttribute("cx",p.x);
      pulse.setAttribute("cy",p.y);
      s.aim(p.x/900,p.y/562.5);
    });
    pulse.remove();
  }
  return {el,focus,text,mark,status,reveal,trace};
}

// The install monitor mirrors the copyable command while the guide walks
// through its effects. The command is display-only, including on mobile.
export function workspacePreview(s,action,stages,command) {
  const names={setup:"Set up",init:"Initialize",rebind:"Rebind",delete:"Disconnect"};
  const b=board(s,"workspace","Workspace  /  "+names[action],"Preview",
    path("M76 154V398",line,4)+stages.map(([name,detail],i)=>{
      const y=154+i*122;
      return dot(76,y,24,"#303036")+center(76,y+9,i+1,24)+
        group("done"+i,dot(76,y,24,"#203b2b")+tick(76,y),0)+
        group("step"+i,rect(133,y-48,729,96)+label(162,y+10,name,27,ink,600)+label(431,y+9,detail,24,muted));
    }).join(""),"");
  const cmd=b.el("status").querySelector("text");
  cmd.setAttribute("font-family","Geist Mono, monospace");
  cmd.setAttribute("font-size","28");
  cmd.textContent=command;
  return async()=>{
    for (const [i,[,,caption]] of stages.entries()) {
      b.mark("step"+i,"warn");
      s.say(caption);
      await s.read();
      b.mark("step"+i,"ok");
      await b.reveal("done"+i);
    }
  };
}

// Approval and Limits are two different Brick kinds. Activating one and
// attaching its exact version are separate operations (docs/features/bricks.md).
function bricks(s,step) {
  const limits=step===2;
  const phases=["Draft","Tested","Signed","Pinned"];
  const steps=phases.map((phase,i)=>{
    const x=93+i*237;
    return group("p"+i,dot(x,153,18,"#33333b")+center(x,208,phase,24,muted))+
      group("done"+i,dot(x,153,18,"#1b3828")+tick(x,153),limits||step===1&&i<3||i===0?1:0);
  }).join("");
  const slot=limits?
    rect(35,117,830,130)+label(60,165,"Tool calls this session",26)+
    group("count",label(836,166,"48 / 50",34,ink,600,"end"))+
    Array.from({length:50},(_,i)=>group("unit"+i,rect(60+i*15.6,192,12,30,3,i<48?tones.ok:"#424249","none"))).join(""):
    [0,1,2].map(i=>wire("link"+i,`M${112+i*237} 153h199`)).join("")+steps;
  const b=board(s,"bricks","Local rules  /  Bricks","Merchant · Payments",
    slot+rule("brick",35,281,345,limits?"small-sessions @1":"approve-push @1",limits?"Limit · 50 calls":"Approval · Push")+
    wire("attach","M380 329H524")+path("M512 319l12 10-12 10",muted)+
    rule("zone",525,281,340,"Payments zone",step===0?"Test target":limits?"Limit pinned":"No rule pinned")+
    group("request",center(450,436,limits?"Read app/pay.py":step===0?"Test case · push payment-fix":"Waiting for a push",26,muted)),
    limits?"Two calls remaining":step===0?"Draft · no effect on agents":"Signed version ready to attach");
  return async()=>{
    if(limits){
      s.say("This Brick caps each session at 50 tool calls.");
      b.mark("brick","warn");
      await s.read();
      for(const n of [49,50]){
        b.text("request",n===49?"Read app/pay.py":"Read app/refunds.py","ok");
        b.text("count",n+" / 50","ok");
        b.el("unit"+(n-1)).firstChild.setAttribute("fill",tones.ok);
        b.focus("count");
        b.status(n===49?"One call remaining":"Limit reached · 50 calls used");
        await s.wait(.92);
      }
      s.say("Two reads use the last two calls.");
      await s.read();
      b.text("request","Call 51  ·  Update app/pay.py","bad");
      await b.trace("attach","bad",false,.64);
      b.mark("zone","bad","Write prevented");
      b.status("Call 51 blocked · app/pay.py is unchanged","bad");
      s.say("The next write stops before it reaches the file.","bad");
    } else if(step===0) {
      b.mark("brick","warn");
      s.say("I draft one rule for pushes that need approval.");
      await s.read();
      await b.trace("link0"); await b.reveal("done1");
      b.mark("zone","warn","Would require approval");
      b.status("Test passed · a push would ask the owner");
      s.say("Testing shows the decision before the rule is active.");
      await s.read();
      await b.trace("link1"); await b.reveal("done2");
      b.mark("brick","ok","Active · version 1");
      b.status("Signed version 1 · ready to reuse","ok");
      s.say("An admin signs this version. Now it can be pinned.","ok");
    } else {
      b.mark("brick","ok","Signed · version 1");
      s.say("I pin the signed version to Payments.");
      await b.trace("attach"); await b.trace("link2"); await b.reveal("done3");
      b.mark("zone","ok","Version 1 pinned");
      await s.read();
      b.text("request","Git push · payment-fix","warn");
      b.mark("zone","warn","Owner approval needed");
      b.status("Push held · no changes sent to the remote","warn");
      s.say("Even with write access, I need approval to push.","warn");
    }
    await s.read();
  };
}

// One checkout task, from the VS Code extension to the reviewer's response.
// The cursor and the drone use the same clock and normalized monitor coordinates.
function pointer(s,b,x,y) {
  const node=b.el("pointer");
  return async (toX,toY)=>{
    await s.animate(.82,t=>{
      const px=x+(toX-x)*t,py=y+(toY-y)*t;
      node.setAttribute("transform",`translate(${px} ${py})`);
      s.aim(px/900,py/562.5);
    });
    x=toX;y=toY;
    await s.animate(.36,t=>{
      const ring=node.querySelector("circle");
      ring.setAttribute("r",8+23*t);
      ring.setAttribute("opacity",1-t);
    });
  };
}
const cursor=(x,y)=>`<g data-key="pointer" transform="translate(${x} ${y})">
  <circle r="0" stroke="white" stroke-width="3" fill="none"/>
  <path d="M0 0L3 32L11 24L18 37L25 33L17 21L29 19Z" fill="white" stroke="#09090a" stroke-width="2"/></g>`;
const vscodeMark=`<path d="M2 11L7 7L15 14L29 1L36 4V32L29 35L15 22L7 29L2 25L10 18ZM6 12V24L12 18ZM20 18L29 25V11Z" fill-rule="evenodd" fill="${ink}"/>`;

function editor(s) {
  const files=["app","pay.py","cart.py","docs","keys"];
  const code=["def submit(order):","key = order.id","return charge(order, key)"];
  const b=board(s,"vscode","Visual Studio Code","merchant  /  main",
    rect(0,79,266,396,0,"#18181c","none")+
    path("M62 79V475M266 79V475M266 139H900M421 79V139",line,2)+
    path("M1 91V146",ink,4)+
    path("M16 103h20l9 9v21H16zM36 103v10h9M11 109v30h27 M34 193l12 12 M17 255V226M17 247Q42 247 42 226 M16 286h12v12H16zM35 286h12v12H35zM16 305h12v12H16zM35 305h12v12H35z",muted,2.5)+
    `<circle cx="27" cy="183" r="13" fill="none" stroke="${muted}" stroke-width="3"/>`+
    [17,42].map(x=>dot(x,226,5,muted)).join("")+dot(17,256,5,muted)+
    label(82,119,"EXPLORER",21,muted,600)+
    group("file",rect(64,201,200,46,0,"#29292f","none"))+
    files.map((f,i)=>{
      const y=178+i*54, file=i===1||i===2;
      return (file?path(`M116 ${y-16}h14v19h-14z`,muted,2):path(i===0?"M83 166l8 8 8-8":`M86 ${y-15}l7 7-7 7`,muted,2.5))+
        label(file?143:111,y,f,25,i===1?ink:muted);
    }).join("")+
    path("M266 80H421",ink,3)+label(289,118,"pay.py",25)+label(381,118,"×",24,muted)+
    label(292,178,"app   ›   pay.py   ›   submit",23,muted)+
    group("scope",label(864,178,"Payments",23,tones.ok,600,"end"),0)+
    group("highlight",rect(341,196,545,129,3,"#20352b","none")+path("M338 196V325",tones.ok,4),0)+
    code.map((v,i)=>label(289,229+i*42,18+i,23,muted)+
      `<text x="${i?393:353}" y="${229+i*42}" style="font: 24px 'Geist Mono',monospace" fill="${ink}">${v}</text>`).join("")+
    path("M266 348H900",line,2)+
    group("add",label(290,422,"Landscape of Agents",26,ink,600)+
      rect(649,375,222,70,9,"#ededee","none")+center(760,419,"+ Add zone",26,"#151517",600))+
    group("form",label(290,389,"App  ›  Payments",26,ink,600)+label(290,439,"Delegated  →  Assisted",25,muted)+
      group("sign",rect(650,376,220,67,9)+center(760,418,"Apply &amp; sign",25,ink,600)),0)+
    cursor(182,256),"Select app/pay.py in Explorer");
  const click=pointer(s,b,182,256);
  return async()=>{
    s.say("Select pay.py in VS Code and open Add zone.");
    await click(198,223);
    await b.reveal("highlight");
    await click(808,415);
    b.el("add").setAttribute("opacity",0);
    await b.reveal("form");
    b.status("Payments inherits the App rules and tightens them");
    await s.read();
    s.say("Set Payments to Assisted. Now every edit needs approval.");
    await click(528,431);
    await s.read();
    s.say("Sign the zone. Its name appears beside the code.","ok");
    await click(794,418);
    b.el("pointer").setAttribute("opacity",0);
    b.mark("sign","ok","✓ Signed");
    await b.reveal("scope");
    b.status("Payments active  ·  app/pay.py requires approval","ok");
    await s.read();
  };
}

const database=(x,y)=>`<g transform="translate(${x} ${y})">`+
  path("M0 9v39c0 14 56 14 56 0V9M0 9C0-4 56-4 56 9S0 22 0 9M0 28c0 14 56 14 56 0",tones.ok,3)+"</g>";
function knowledge(s) {
  const b=board(s,"flows","Checkout workflow","app/pay.py",
    rule("entry",29,116,201,"submit","pay.py")+
    wire("calls","M230 164H302")+rule("payment",302,116,215,"charge","payments.py")+
    wire("save","M517 164H591")+
    group("store",rect(591,103,281,122)+database(610,134)+label(687,153,"Knowledge",26,ink,600)+label(687,190,"Awaiting trace",23,muted))+
    wire("retrieve","M732 225V292")+
    group("facts",rect(29,292,843,153)+
      path("M52 368H846",line,2)+
      label(54,341,"Semantic Anchor",25,muted)+label(310,341,"Keep the same key on every retry",26)+
      label(54,417,"Approval Brick",25,muted)+label(310,417,"Ask before pushing payment code",26),0),
    "Agent task  ·  Add a retry to card payments");
  return async()=>{
    b.mark("entry","warn");s.say("I trace submit to charge and identify the checkout flow.");
    await b.trace("calls");b.mark("payment","ok");await s.read();
    b.status("You approve the checkout trace");
    s.say("I save the approved call path to the knowledge base.");
    await b.trace("save");b.mark("store","ok","Saved  ·  v1");await s.read();
    b.status("Retrieved the anchor and Brick before editing","ok");
    s.say("The anchor tells me how to retry. The Brick controls pushes.");
    await b.trace("retrieve");await b.reveal("facts");await s.read();
  };
}

function routing(s) {
  const routes=[
    ["docs/","Autonomous","Edit directly","Guide updated"],
    ["app/pay.py","Assisted","Ask owner","Approved"],
    ["keys/","Observe","No writes","Blocked"]
  ];
  const b=board(s,"zones","Zone decisions","Checkout  /  Retry",
    group("agent",rect(28,216,180,105)+center(118,258,"Agent",28,ink,600)+center(118,294,"Edit file",24,muted))+
    routes.map(([file,level,action],i)=>{
      const y=148+i*120;
      return wire("in"+i,`M208 269H250V${y}H304`)+
        rule("zone"+i,304,y-48,248,file,level)+wire("out"+i,`M552 ${y}H636`)+
        group("result"+i,rect(636,y-34,232,68,34)+center(752,y+9,action,25,muted,600));
    }).join(""),"Match each file to its strictest zone");
  return async()=>{
    for(const [i,tone] of ["ok","warn","bad"].entries()){
      s.say(["I can update the retry guide on my own.","I need your approval to change the payment code.","I can read keys, but the zone blocks writes."][i]);
      await b.trace("in"+i,tone);b.mark("zone"+i,tone);
      await b.trace("out"+i,tone);
      b.mark("result"+i,tone,i===1?"Waiting…":routes[i][3]);
      b.status(["Saved docs/retries.md","Payment retry paused for human review","Write denied  ·  The key stays unchanged"][i],tone);
      await s.read();
      if(i===1){
        s.say("You approve the retry. I keep the original key.","ok");
        b.mark("result1","ok","Approved");
        b.status("app/pay.py updated after approval","ok");await s.read();
      }
      if(i===2){
        await b.trace("out2","bad");
        b.mark("result2","bad","Blocked ×2");
        b.status("Two blocked writes to keys/ flagged for review","bad");
        s.say("I repeated a blocked request. Both attempts go into the report.","bad");
        await s.read();
      }
    }
  };
}

function actionReport(s) {
  const changes=["pay.py","test_pay.py","retries.md","test_pay.py","pay.py"];
  const b=board(s,"report","Agent action report","Checkout  /  Session 42",
    group("summary",
      [["9","Tool calls"],["5","Changes"],["2","Grievances"],["1","Repeat"]].map(([num,name],i)=>{
        const x=30+i*214;
        return group("metric"+i,rect(x,104,197,108)+center(x+98,155,num,39,ink,600)+center(x+98,191,name,23,muted));
      }).join("")+
      label(32,264,"Last 5 changes",26,ink,600)+
      changes.map((f,i)=>group("file"+i,rect(31+i*170,284,157,56,8)+center(109+i*170,320,f,23),.28)).join("")+
      group("issue",rect(31,370,837,77,10,"#29191c","#804047")+cross(68,408)+label(97,417,"keys/  ·  Same denied request attempted twice",26,tones.bad),0))+
    group("review",
      label(34,131,"Send report",24,muted)+
      ["Slack","Gmail","WhatsApp","PR comment"].map((v,i)=>group("channel"+i,badge([200,337,471,669][i],101,[122,119,183,200][i],v))).join("")+
      rect(32,172,836,275,12)+
      label(59,217,"Slack   /   #code-review",26,ink,600)+
      label(59,261,"2 denied writes to keys/   ·   1 repeated request",25,tones.bad)+
      path("M59 285H841",line,1.5)+label(59,332,"Reviewer’s lesson",24,muted)+
      group("share",rect(588,302,254,55,8)+center(715,338,"Approve &amp; share",24,ink,600))+
      group("lesson",label(59,406,"",27,ink,500))+cursor(416,377),0),
    "Session closed  ·  Evaluating recorded actions");
  return async()=>{
    s.say("The evaluator found five changes across nine calls.");
    b.mark("metric0","warn");b.mark("metric1","ok");
    for(let i=0;i<5;i++) await b.reveal("file"+i);
    await s.read();
    b.mark("metric2","bad");b.mark("metric3","bad");await b.reveal("issue");
    b.status("Needs review  ·  Two denials, one repeated input","bad");
    s.say("Both denials count as grievances. One was a repeat.","bad");await s.read();
    s.say("You chose Slack for reports. You can also share on a PR.");
    await s.animate(.35,t=>b.el("summary").setAttribute("opacity",1-t));
    await b.reveal("review");
    b.mark("channel0","ok");b.status("Report delivered to #code-review","ok");
    await s.read();
    const lesson="Ask the owner before retrying a blocked write.";
    b.status("Edit the lesson before sharing it with the agent");
    s.say("You write the lesson and approve it.");
    await s.animate(2.25,t=>b.text("lesson",lesson.slice(0,Math.ceil(lesson.length*t)),"warn"));
    await pointer(s,b,416,377)(758,338);
    b.el("pointer").setAttribute("opacity",0);b.mark("share","ok","✓ Shared");
    b.status("Approved guidance  ·  Same agent and scope","ok");
    await s.read();
    s.say("Next time I work here, I’ll retrieve your guidance.","ok");
    await s.animate(.4,t=>b.el("review").setAttribute("opacity",1-t));
    await b.reveal("summary");
    b.status("Report sent via Slack  ·  Lesson approved and shared","ok");
    await s.read();
  };
}

function zones(s,step) {
  return [editor,knowledge,routing,actionReport][step](s);
}

// tests/fixtures/network/dashboard/review-preset.json has a reviewer pass
// prerequisite on the tester, and no direct reviewer-to-tester edge.
function network(s,step) {
  const nodes=[["editor",178,151,"Editor","Edit src/**"],["reviewer",717,151,"Reviewer","Read only"],["tester",717,363,"Tester","Run tests"]];
  const b=board(s,"network","Agents  /  Network","MER-184 · Review",
    wire("inspect","M307 151H588")+wire("test","M178 214V363H588")+
    (step?wire("denied","M717 214V300"):"")+
    center(449,132,"Review",23,muted)+center(383,342,"Approved patch",23,muted)+
    nodes.map(([id,x,y,name,role])=>group(id,
      rect(x-129,y-56,258,119,19)+
      center(x,y-14,name,28,ink,600)+center(x,y+17,role,21,muted)+
      center(x,y+46,id==="tester"?"Held":"Ready",21,muted))).join("")+
    group("gate",badge(277,226,290,step?"No direct route":"Review required"))+
    group("stop",cross(717,263),0)+
    group("event",center(450,456,"Patch 1 · awaiting review",24,muted)),
    "The tester waits for a passing review");
  return async()=>{
    if(step){
      b.mark("reviewer","warn","Sending request");
      b.text("event","Reviewer requests a test","warn");
      s.say("The reviewer tries to send work directly to the tester.");
      await s.read();
      await b.trace("denied","bad",false,.5);
      await b.reveal("stop");
      b.mark("reviewer","bad","Message refused");
      b.text("event","No message delivered","bad");
      b.status("Blocked · reviewer has no route to tester","bad");
      s.say("The signed network allows only the editor to do that.","bad");
    } else {
      s.say("The editor sends the exact patch for review.");
      b.mark("editor","warn","Patch 1");
      await b.trace("inspect","warn");
      b.mark("reviewer","warn","Checking patch");
      await s.read();
      b.mark("reviewer","bad","Changes requested");
      b.text("event","Patch 1 returned · tester still held","bad");
      s.say("A change request sends it back. Tests stay on hold.");
      await b.trace("inspect","bad",true);
      b.mark("editor","warn","Revising patch");
      await s.read();
      b.mark("editor","ok","Patch 2");
      b.text("event","Patch 2 · new review","warn");
      await b.trace("inspect");
      b.mark("reviewer","ok","Patch 2 passed");
      b.mark("gate","ok","Review passed");
      b.status("Patch 2 cleared for testing","ok");
      s.say("Only the reviewed revision can reach the tester.");
      await b.trace("test");
      b.mark("tester","warn","Running suite");
      await s.read();
      b.mark("tester","ok","Tests passed");
      b.text("event","Patch 2 · review and tests passed","ok");
      b.status("Run complete · permissions unchanged","ok");
      s.say("The tester ran the suite without gaining edit access.","ok");
    }
    await s.read();
  };
}

function sessions(s,step) {
  const events=[
    [["TicketCard.ts","In task scope"],["Owner approval","Required once"],["Write","Waiting"]],
    [["EscalationService.ts","Edit requested"],["Task scope","Checking path"],["File on disk","Checking"]],
    [["Session window","Ends automatically"],["Compare files","Pending"],["Verify policy","Pending"]]
  ][step];
  const b=board(s,"sessions","Sessions  /  MER-184","Claude · Enforce",
    rect(33,102,314,348)+
    `<circle cx="190" cy="248" r="100" stroke="#39393e" stroke-width="11" fill="none"/>
      <circle data-key="arc" cx="190" cy="248" r="100" stroke="${tones.ok}" stroke-width="11" fill="none" pathLength="1" stroke-dasharray="1 1" transform="rotate(-90 190 248)"/>`+
    group("clock",center(190,252,["30:00","24:10","00:03"][step],45,ink,600))+
    center(190,287,step===2?"final seconds":"time left",22,muted)+center(190,410,"src/tickets/**",26)+
    events.map(([title,detail],i)=> rule("event"+i,407,110+115*i,457,title,detail)+
      group("check"+i,step===1&&i===1?cross(815,158+115*i):tick(815,158+115*i),0)).join("")+
    path("M386 156V388")+[156,271,386].map(y=>dot(386,y,7,"#9b9ba4")).join(""),
    ["30 minutes · only ticket files may change","Requested file is in src/escalation/","Closing the task and reconciling changes"][step]);
  const arc=b.el("arc");
  arc.setAttribute("stroke-dashoffset",[0,.195,0][step]);
  async function event(i,tone,text) {
    b.mark("event"+i,tone,text);
    await b.reveal("check"+i);
  }
  return async()=>{
    if(step===0){
      s.say("I get 30 minutes to work on ticket files.");
      b.focus("clock");
      await event(0,"ok","Inside src/tickets/");
      await s.read();
      b.mark("event1","warn","Waiting for the owner");
      b.status("TicketCard.ts · write held for approval");
      s.say("This edit also needs the owner’s approval.");
      await s.read();
      await event(1,"ok","This exact edit only");
      await event(2,"ok","TicketCard.ts updated");
      b.text("clock","29:58","ok");
      b.status("Approval used · a replay would be refused","ok");
      s.say("The approval works once, for these exact arguments.","ok");
    } else if(step===1){
      b.mark("event0","warn","In src/escalation/");
      s.say("This request changes an escalation rule.");
      await s.read();
      await event(1,"bad","Outside src/tickets/");
      b.status("Write denied before the file changes","bad");
      s.say("My task only covers ticket files.");
      await s.read();
      await event(2,"ok","No changes detected");
      b.status("Prevented · the escalation rule is intact","bad");
      s.say("The timeline records the refusal and the unchanged file.","bad");
    } else {
      s.say("Watch what happens when time runs out.");
      b.focus("clock");
      await s.animate(3,t=>{
        b.text("clock","00:0"+Math.ceil(3*(1-t)),"warn");
        arc.setAttribute("stroke-dashoffset",t);
      });
      await event(0,"ok","Expired · writes closed");
      await s.read();
      s.say("Crane compares the actual changes with the approved edit.");
      await event(1,"ok","Only TicketCard.ts changed");
      await s.read();
      await event(2,"ok","Compliant");
      b.status("Verified · actual changes match the task","ok");
      s.say("The change on disk matches the approved operation.","ok");
    }
    await s.read();
  };
}

// A retrace keeps the approved path intact while the added branch is reviewed.
function flows(s,step) {
  if(step===2)return knowledge(s);
  const nodes=[
    ["submit",27,227,"submit","pay.py"], ["price",336,123,"price","pricing.py"],
    ["charge",336,336,"charge","cards.py"], ["fee",645,102,"fee","fees.py"],
    ["ledger",645,353,"record","ledger.py"],
  ];
  const b=board(s,"flows","Flows  /  Checkout",step?"Compare  r1 → r2":"Trace · Revision 1",
    wire("pricing","M253 275H294V171H336")+wire("card","M253 275H294V384H336")+
    wire("rate","M562 171H598V150H645")+wire("receipt","M562 384H598V401H645")+
    nodes.map(([key,x,y,name,file])=>rule(key,x,y,226,name,file)).join("")+
    (step?wire("added","M562 171H598V273H645")+
      group("delta",rule("promo",645,225,226,"promo_discount","New call"),0):"")+
    group("count",center(448,285,step?"5 functions":"1 entry point",24,muted)),
    step?"Approved trace · 5 functions and 4 calls":"Starting at CheckoutService.submit");
  return async()=>{
    if(!step){
      b.mark("submit","warn");
      s.say("Start at checkout. I follow its calls across files.");
      for(const [edge,id] of [["pricing","price"],["rate","fee"]]) {
        await b.trace(edge);
        b.mark(id,"ok");
      }
      b.text("count","3 functions");
      await s.read();
      s.say("Pricing calls the fee rule. Charging reaches the ledger.");
      for(const [edge,id] of [["card","charge"],["receipt","ledger"]]) {
        await b.trace(edge);
        b.mark(id,"ok");
      }
      b.text("count","5 functions");
      b.status("Draft · 5 functions and 4 calls");
      await s.read();
      b.mark("submit","ok");
      b.status("Revision 1 approved · trace saved as context","ok");
      s.say("A person approves the trace for future agents.","ok");
    } else {
      b.mark("price","warn");
      s.say("I retrace the same entry point after a pricing change.");
      await s.read();
      await b.trace("added","warn");
      await b.reveal("delta");
      b.mark("promo","warn","Needs review");
      b.text("count","+1 function","warn");
      b.status("Draft revision 2 · 1 new function and 1 new call");
      s.say("One new call stands out against the approved trace.");
      await s.read();
      b.mark("promo","ok","Reviewed");
      b.text("count","6 functions","ok");
      b.status("Revision 2 approved · revision 1 retained","ok");
      s.say("The owner approves the discount. Both revisions remain available.","ok");
    }
    await s.read();
  };
}

// Selected rows from tests/fixtures/prverify/golden/{blocked,verified}.md.
function report(s,step) {
  const controls=[
    ["Task scope","Outside scope","Inside scope"],
    ["Protected code","1 violation","Not applicable"],
    ["Flow contracts","4 unresolved","Passed"],
    ["Required tests","1 passed · 1 failed","2 passed"],
    ["Policy or workflow changes","None","None"],
    ["Trusted baseline","Verified","Verified"],
  ];
  const b=board(s,"report","Pull request  /  MER-184","main ← HEAD",
    group("verdict",rect(32,107,836,83,15)+label(56,159,step?"Rechecking the fix":"Checking proposed changes",32,ink,600))+
    controls.map(([name],i)=>group("r"+i,path(`M33 ${239+i*43}H867`,line,1.4)+
      dot(55,217+i*43,7,"#666670")+label(80,226+i*43,name,25)+
      label(840,226+i*43,"Pending",25,muted,500,"end"))).join(""),
    step?"Previous finding · checks.js line 24":"Comparing the branch with its trusted base");
  async function check(i){
    const tone=step && i===1 ? "idle" : (!step && i<4 ? "bad" : "ok");
    b.el("r"+i).querySelector("circle").setAttribute("fill",tones[tone]);
    b.text("r"+i,controls[i][step+1],tone);
    b.focus("r"+i);
    await s.wait(.6);
  }
  return async()=>{
    if(step){
      s.say("The author restored the protected check. I verify the new head.");
      await check(0); await check(1);
      b.status("Protected lines restored · change is in scope");
      await s.read();
      s.say("The contracts pass and both required tests succeed.");
      await check(2); await check(3); await check(4); await check(5);
      await s.read();
      b.mark("verdict","ok","Verified  ·  5 required checks passed");
      b.status("Report only · 1 advisory denial, no file change","ok");
      s.say("A prevented edit stays in the report as an advisory.","ok");
    } else {
      s.say("This pull request also touches a protected eligibility check.");
      await check(0); await check(1);
      b.status("src/tickets/checks.js · line 24 · ELIGIBILITY","bad");
      await s.read();
      s.say("The report also finds unresolved contracts and a failed test.");
      await check(2); await check(3); await check(4); await check(5);
      await s.read();
      b.mark("verdict","bad","Changes required");
      b.status("checks.js:24 · restore the lines or ask the owner","bad");
      s.say("Restore the protected check, then fix the failing test.","bad");
    }
    await s.read();
  };
}

// A scene opens synchronously for the camera approach. Each replay creates
// its own SVG so an interrupted animation cannot update another workflow.
export const WORKFLOWS = Object.fromEntries(
  Object.entries({bricks,zones,network,sessions,flows,report}).map(([id,render])=>[id,{
    open(s,step=0){ return render(s,step); },
  }])
);

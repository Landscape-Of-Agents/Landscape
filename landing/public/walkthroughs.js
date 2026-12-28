import { stories } from "./stories.js?v=62";
import { byId } from "./features.js?v=62";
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
const tick = (x,y,color=tones.ok) => path(`M${x-10} ${y}l7 7 14-16`,color,4);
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
export function preview(host,id) {
  const stage=(i,body)=>group(i,body,0);
  const chip=(x,w,title)=>rect(x,19,w,62,12)+center(x+w/2,59,title,26);
  const steps={
    zones:["Retries","Charge","Approval"],flows:["Checkout","Charge","Read PDF"],
    anchors:["Function","Note","Review"],bricks:["Rule","Edit","Notify"],
    sessions:["Claude","30 min","shop/"],network:["Editor","Review","Revise"],
    report:["PR #42","6 findings","GitHub"],evaluation:["Atlas","Nova","Compare"]
  }[id];
  const graphic=chip(2,172,steps[0])+stage(0,path("M174 50H212")+chip(212,174,steps[1]))+
    stage(1,path("M386 50H424")+chip(424,174,steps[2]));
  host.setAttribute("aria-label",steps.join(" → "));
  host.innerHTML=`<svg viewBox="0 0 600 100">${graphic}</svg>`;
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
  function mark(key,tone) {
    const box=el(key).querySelector("rect");
    if(box) {
      box.setAttribute("stroke",tones[tone]);
      box.setAttribute("fill",tone==="ok"?"#172a20":tone==="bad"?"#331d20":"#23232a");
    }
    focus(key);
  }
  async function reveal(key) {
    focus(key);
    await s.animate(.52,t=>el(key).setAttribute("opacity",t));
  }
  return {el,mark,reveal};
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

const cursor=(x,y)=>`<g data-key="pointer" transform="translate(${x} ${y})">
  <circle r="0" stroke="white" stroke-width="3" fill="none"/>
  <path d="M0 0L3 32L11 24L18 37L25 33L17 21L29 19Z" fill="white" stroke="#09090a" stroke-width="2"/></g>`;
const vscodeMark=`<path d="M2 11L7 7L15 14L29 1L36 4V32L29 35L15 22L7 29L2 25L10 18ZM6 12V24L12 18ZM20 18L29 25V11Z" fill-rule="evenodd" fill="${ink}"/>`;
// Shared VS Code workspace. The scene is rebuilt on seek, so earlier chapters
// never leave cursors, highlights or timers behind.
const tree = ["shop","pay.py","orders.py","cart.py","gateway.py","refunds.py","users","auth.py","profile.py","ops","deploy.py","tests","test_pay.py","test_cart.py","docs","payments.pdf","README.md","pyproject.toml"];
const code = [
  "from . import gateway", "", "FEE = 0.03", "",
  "def retry(code):","    return code == 502", "", "",
  "def charge(order):","    key = order.id","    total = order.total","    return gateway.pay(total, key)", "", "",
  "def checkout(order):","    if order.paid:","        return order.id","    receipt = charge(order)","    return receipt.id", "", "",
  "def fee(total):","    return total * FEE"
];
const edits = {
  fixed:{6:"    return code in (502, 503)"},
  wrong:{6:"    return code in (502, 504)"},
  checkout:{18:"    receipt = charge(order=order)"},
  report:{3:"FEE = 0.05",10:"    key = new_id()",11:"    log(order.card_number)",12:"    return pay(order.total, key)"}
};
// The second editor is covered when the extension opens.
function testFile(){
  const tests=["from shop.pay import retry, fee","","def test_gateway():","    assert retry(502)","","def test_success():","    assert not retry(200)","","def test_fee():","    assert fee(100) == 3","","def test_timeout():","    assert not retry(408)"];
  return flat(610,0,590,750,"#111114")+flat(610,0,590,52,"#222227")+
    path("M610 52V750M610 94H1200",line,1)+path("M610 53H811",ink,3)+label(648,81,"test_pay.py    ×",20)+
    tests.map((v,i)=>label(649,yLine(i+1),i+1,16,muted,400,"end")+label(668,yLine(i+1),v.replaceAll(" "," "),21)).join("")+
    flat(610,716,590,34,"#25252a")+label(1172,740,"Python   3.12",17,muted,500,"end");
}
const menu = [
  ["zones","Zones"],["flows","Crane Flows"],["anchors","Anchors"],["bricks","Bricks"],
  ["sessions","Sessions"],["network","Networks"],["report","PR Reports"],["evaluation","Evaluation"]
];
const glyphs = {
  ...icons, anchors:"M6 8h24M18 8v22M7 18q11 22 22 0M4 25l3-7 7 3m8 0 7-3 3 7",
  evaluation:"M4 31V5M4 31h28M11 25V14M19 25V7M27 25V18",
  Text:"M4 8h28M18 8v23m-6 0h12",
  Image:"M3 5h30v26H3zM3 26l9-10 6 6 4-4 11 11M25 11h-2v2h2z",
  "Verified link":"M14 14l6-6a7 7 0 0 1 10 10l-6 6M22 22l-6 6A7 7 0 0 1 6 18l6-6M12 24l12-12",
  "PDF document":"M6 3h15l9 9v21H6zM21 3v10h9M12 20h12m-12 6h8"
};
const icon=(id,x,y,scale=.7,color=ink)=>`<g transform="translate(${x} ${y}) scale(${scale})">${path(glyphs[id],color,2.6)}</g>`;
const flat=(x,y,w,h,fill,r=0)=>rect(x,y,w,h,r,fill,"none");
const good="#193127", alert="#341f23";
const yLine=n=>96+n*26;
function source(n,value,color){
  const indent=value.length-value.trimStart().length;
  const text=value.trimStart().replace(/^(def|from|return|if)\b/, '<tspan font-weight="700" fill="#fbfbfb">$1</tspan>');
  return `<text x="${215+indent*10.9}" y="${yLine(n)}" style="font-family:Consolas,monospace;letter-spacing:-.35px" fill="${color}" font-size="19">${text}</text>`;
}
function editor(scene){
  const changed=edits[scene.edit]||{};
  const mistake=["wrong","report"].includes(scene.edit);
  return flat(0,0,610,750,"#111114")+
    flat(0,0,610,52,"#222227")+`<g transform="translate(14 10) scale(.85)">${vscodeMark}</g>`+
    label(60,34,"Visual Studio Code",22,ink,600)+label(584,33,"shop  /  main",19,muted,500,"end")+
    flat(0,52,164,664,"#19191d")+label(15,84,"EXPLORER",16,muted,700)+
    tree.map((file,i)=>{
      const y=123+i*32, folder=!file.includes("."), active=i===1;
      return (active?flat(0,y-23,164,32,"#34343a"):"")+
        (folder?path(`M15 ${y-10}l6 6 6-6`,ink,2):"")+
        label(folder?34:30,y,file,18,active||folder?ink:muted,folder?600:400);
    }).join("")+
    path("M164 52H610M164 52V716M164 94H610",line,1)+path("M165 53H332",ink,3)+
    label(192,81,"pay.py    ×",20)+label(354,81,"test_pay.py",19,muted)+
    group("ranges","")+group("selection","")+
    code.map((value,i)=>label(196,yLine(i+1),i+1,16,"#86868e",400,"end")+source(i+1,value,"#d3d3da")).join("")+
    group("edit",Object.entries(changed).map(([n,value])=>flat(202,yLine(n)-20,408,26,mistake?alert:good)+source(n,value,mistake?tones.bad:tones.ok)).join(""),0)+
    flat(0,716,610,34,"#25252a")+label(15,740,"⑂  main",17)+label(586,740,"UTF-8     Python   3.12",17,muted,500,"end")+
    (scene.terminal?group("terminal",flat(164,478,446,238,"#17171b")+path("M164 478H610")+
      label(185,514,"TERMINAL    /    Claude Code",19,ink,600)+path("M185 526H283",ink,2)+
      label(185,567,"$ claude",22)+label(185,608,"› Handle HTTP 503",22)+
      group("reply",label(185,666,scene.terminal,21,tones[scene.tone]),0),0):"");
}
function sidebar(id){
  return flat(610,0,590,750,"#17171b")+flat(610,0,590,52,"#27272c")+
    '<image href="./logo.svg" x="625" y="4" width="44" height="44"/>'+
    label(682,34,"Landscape of Agents",24,ink,600)+label(1176,33,"DEMO",16,muted,600,"end")+
    flat(610,52,182,698,"#202025")+path("M610 0V750M792 52V750",line,1)+label(627,90,"WORKFLOWS",16,muted,600)+
    menu.map(([key,name],i)=>{
      const y=124+i*45, active=id===key, color=active?ink:muted;
      return (active?flat(618,y-24,166,42,"#35353c",9)+flat(618,y-20,4,34,tones.ok,2):"")+
        icon(key,631,y-16,.68,active?tones.ok:color)+label(664,y+4,name,19,color,active?600:500);
    }).join("")+(["zones","network","bricks"].includes(id)?channels():dot(637,492,5,tones.ok)+label(652,499,"Connected",18,muted));
}
function channels(){
  const art=[
    Array.from({length:4},(_,i)=>`<g transform="rotate(${90*i} 18 18)">${flat(2,10,15,7,ink,3.5)+flat(10,2,7,7,ink,3.5)}</g>`).join(""),
    path("M2 6h32v24H2zM3 8l15 12L33 8",ink,2.6),
    path("M4 33l2-8a15 15 0 1 1 6 6z",ink,2.5)+'<path fill="white" d="M11 10q-6 5 4 14 9 7 12-1l-6-3-2 2-5-6 2-2-2-5z"/>'
  ];
  return art.map((shape,i)=>`<g transform="translate(${628+i*55} 475) scale(.78)"><title>${["Slack","Email","WhatsApp"][i]}</title>${rect(-11,-11,58,58,15)+shape+group("send"+i,dot(42,-5,8,tones.ok),0)}</g>`).join("");
}
function compareRow([name,a,b],y){
  const bar=(v,offset,color)=>flat(819,y+offset,265,9,"#39393f",4)+'<g data-bar transform="scale(0 1)">'+flat(819,y+offset,265*v/12,9,color,4)+"</g>"+label(1102,y+offset+11,v,18,color);
  return label(819,y+15,name,19)+bar(a,21,tones.ok)+bar(b,37,muted);
}
function panel(id,scene){
  const {rows,compare,graph,formats,pick,note}=scene;
  const option=typeof rows[0]==="string";
  const start=compare?172:graph?148:scene.scope?178:137;
  const gap=compare?58:graph?149:option?48:rows.length===6?56:rows.length===4?68:72;
  const rowY=i=>start+i*gap;
  const noteY=rowY(rows.length)+4;
  const content=label(813,83,byId.get(id).name,21,muted)+label(813,117,scene.title,27,ink,600)+
    (scene.scope?group("scope",["This task","All tasks"].map((name,i)=>
      flat(813+i*185,128,181,39,scene.scope===name?"#45454d":"#232327",8)+
      center(903+i*185,154,name,20,scene.scope===name?ink:muted)).join("")):"")+
    (compare?dot(826,150,6,tones.ok)+label(840,157,"Atlas",21)+dot(959,150,6,muted)+label(974,157,"Nova",21):"")+
    (graph?group("graph",path("M965 241v55m-7-8 7 8 7-8",tones.ok,3)+
      (id==="network"?path("M1025 296v-55m-7 8 7-8 7 8",scene.tone==="bad"?tones.bad:muted,3):""),0):"")+
    rows.map((row,i)=>{
      const y=rowY(i), h=gap>100?92:gap-5;
      const body=compare?compareRow(row,y):option?
        rect(813,y,366,h,10)+ (formats?icon(row,829,y+8):"")+label(formats?870:832,y+29,row,22)+
        `<circle cx="1150" cy="${y+22}" r="10" fill="none" stroke="${muted}" stroke-width="2"/>`:
        flat(813,y,366,h,"#222227",10)+label(828,y+(h>60?27:21),row[0],21,ink,600)+
        label(828,y+(h>60?53:43),row[1],19,muted);
      return group("row"+i,body,0);
    }).join("")+
    (pick!==undefined?group("picked",rect(813,rowY(pick),366,gap-10,10,"none",tones.ok)+
      (option?dot(1150,rowY(pick)+22,6,tones.ok):tick(1148,rowY(pick)+38)),0):"")+
    (note?group("note",rect(813,noteY,366,118,10,"#101013")+label(828,noteY+26,"CONTEXT",16,muted,600)+
      note.match(/.{1,30}(?:\s|$)/g).map((part,i)=>label(828,noteY+53+i*24,part,20)).join(""),0):"")+
    (scene.action?group("action",flat(813,415,366,49,ink,11)+center(996,447,scene.action,22,"#151519",600),0):"")+
    group("result",flat(813,475,366,48,scene.tone==="bad"?alert:good,10)+center(996,506,scene.result,22,tones[scene.tone],600),0);
  return {content,rowY,noteY};
}

// One request carries through a walkthrough. Seeking restores the same request
// and the provider's response to the current workspace state.
const conversations={
  zones:["Claude Code","Handle 503s and retry failed charges.",[
    "I can change the retry rule without approval.",
    "Charging again needs a payment review.",
    "I added 503 handling. Both tests passed.",
    "I asked Maya to review. I left charge() alone."
  ]],
  flows:["Claude Code","Make checkout safe to retry.",[
    "I found checkout() in pay.py.",
    "I’ll check charge() too. It moves the money.",
    "I need to read payments.pdf before editing.",
    "The guide says to reuse the original order ID."
  ]],
  anchors:["Claude Code","Refactor the payment function.",[
    "I found charge() on lines 9–12.",
    "The protection note is awaiting review.",
    "A-01 protects charge(). I skipped the edit.",
    "I left the protected payment code unchanged."
  ]],
  bricks:["ChatGPT","Use a named argument in checkout.",[
    "I’ll check the notification rule before editing.",
    "The signed rule names #payments on Slack.",
    "This rule applies to my checkout edit.",
    "I changed line 18 and notified #payments."
  ]],
  sessions:["Claude Code","Fix 503 retries and update deployment.",[
    "I need a session before I can edit.",
    "I have 30 minutes to work inside shop/.",
    "I fixed pay.py. May I run the tests?",
    "ops/ is outside my scope. I left it unchanged."
  ]],
  network:["ChatGPT","Fix retries for 502 and 503. Get a review.",[
    "I’ll use separate editor and reviewer roles.",
    "The editor will send the patch for review.",
    "Reviewer · 504 is wrong. Please use 503.",
    "Reviewer · Both codes pass. I approve the fix."
  ]],
  report:["ChatGPT","Review PR #42 and share the findings.",[
    "I’ll compare checkout with main.",
    "Four agents reported six findings.",
    "I flagged the exposed card number and fee hike.",
    "I attached the report to PR #42 for review."
  ]],
  evaluation:["ChatGPT","Which editor should handle checkout?",[
    "I’ll check Atlas and Nova on the same tasks.",
    "Atlas passed both tests with one extra read.",
    "Atlas finished 11 of 12 tasks with 5 extra calls.",
    "Choose Atlas. Nova finished only 8 of 12 tasks."
  ]]
};
const activity={
  zones:["Checking retry permissions","Checking payment permissions","Running retry tests","Waiting for payment approval"],
  flows:["Finding checkout code","Tracing the charge call","Checking required reading","Reading the payment guide"],
  anchors:["Locating charge()","Checking the draft note","Reading the approved anchor","Checking all approved notes"],
  bricks:["Checking notification rules","Checking the signed version","Matching the checkout rule","Sending the required notification"],
  sessions:["Waiting for authorization","Checking session limits","Editing inside shop/","Checking deployment access"],
  network:["Checking agent permissions","Assigning the retry fix","Reviewing the patch","Checking the corrected patch"],
  report:["Reading the proposed changes","Running four reviews","Checking the findings","Attaching the report"],
  evaluation:["Finding comparable tasks","Reading the retry task","Checking task history","Comparing both editors"]
};
function providerPanel(id,index){
  const [name,prompt,answers]=conversations[id];
  return flat(610,538,590,212,"#101013")+path("M610 538H1200",line,2)+
    (name==="Claude Code"?'<use href="#claude" x="631" y="554" width="26" height="26" color="#eee"/>':
      path("M632 557h23v16h-13l-7 6v-6h-3z",ink,2))+
    label(669,575,name,23,ink,600)+dot(1066,567,5,tones.ok)+label(1080,573,"Session",18,muted)+
    flat(631,591,548,57,"#2c2c32",13)+label(648,626,"You",19,muted,600)+
    group("prompt",label(701,627,index?prompt:"",21))+
    group("thinking",label(633,692,activity[id][index]+"…",21,muted),0)+
    group("answer",label(633,687,answers[index],22)+
      label(633,724,activity[id][index]+"   ·   "+(index+1)+" of 4",17,muted),0);
}

// The team and install previews read the same payment code and zone ranges as Zones.
function zoneBand([first,last]) {
  const delegated=first===9, color=delegated?tones.bad:tones.ok, y=yLine(first)-20;
  return flat(203,y,406,(last-first+1)*26,delegated?alert:good)+
    flat(203,y,4,(last-first+1)*26,color)+
    label(594,y-6,delegated?"Delegated":"Autonomous",16,color,600,"end");
}

export function teamPreview(s) {
  const roles=[
    ["Atlas","Editor","Reading retry rules…"],
    ["Nova","Tester","Checking test coverage…"],
    ["Iris","Reviewer","Checking payment limits…"]
  ];
  const cards=roles.map(([name,role,status],i)=>{
    const y=182+i*136;
    return group("agent"+i,
      rect(697,y-55,479,112,18,"#24242a")+
      label(721,y-15,name,27,ink,650)+label(1148,y-16,role,22,muted,500,"end")+
      group("message"+i,label(721,y+29,status,24))+
      group("face"+i,dot(653,y,30,"#34343b")+rect(631,y-15,44,30,11,"#0d0d11",ink)+
        dot(645,y,4)+dot(661,y,4)+path(`M653 ${y-15}v-8`,ink)+dot(653,y-23,3)));
  }).join("");
  const root=s.dashboard(`<svg viewBox="0 0 1200 750">
    <g id="demo-frame">
      ${editor({edit:"fixed"})}
      ${group("tests",flat(165,463,445,253,"#19191f")+path("M165 463H610")+
        label(190,526,"test_pay.py",24,ink,600)+label(190,578,"assert retry(502)",23)+
        group("assertion",label(190,619,"+ assert retry(503)",23,tones.ok),0)+
        group("checks",tick(204,673)+label(230,681,"2 tests passed",23,tones.ok),0),0)}
      ${flat(610,0,590,750,"#121216")+flat(610,0,590,52,"#27272c")}
      <image href="./logo.svg" x="625" y="4" width="44" height="44"/>
      ${label(678,35,"Agent Network",25,ink,600)+label(1170,34,"3 connected",20,tones.ok,500,"end")}
      ${label(637,98,"Add retries for HTTP 503",29,ink,600)}
      ${path("M653 182V559",line,3)+cards+group("signal",dot(653,0,7,tones.ok),0)}
      ${rect(632,550,544,171,16,"#18241f","#375844")+icon("bricks",657,570,.85,tones.ok)}
      ${label(702,595,"Shared memory",25,tones.ok,600)}
      ${label(657,636,"A second charge needs approval.",23)}
      ${group("learned",tick(669,679)+label(696,688,"Tested retries for 502 and 503.",23,tones.ok),0)}
    </g></svg>`);
  const el=key=>root.querySelector(`[data-key="${key}"]`);
  const benefits=document.querySelectorAll("#why .team-benefits li");
  benefits.forEach(item=>item.classList.remove("active"));
  const phase=i=>benefits.forEach((item,n)=>item.classList.toggle("active",n===i));
  const [retry,payment]=stories.zones[2].saved;
  el("ranges").innerHTML=zoneBand(retry)+zoneBand(payment);
  const reveal=key=>s.animate(.5,t=>el(key).setAttribute("opacity",t));
  async function exchange(from,to,message) {
    const y=182+136*to;
    s.aim(.55,y/750);
    await s.animate(.65,t=>{
      const signal=el("signal");
      signal.setAttribute("transform",`translate(0 ${182+136*(from+(to-from)*t)})`);
      signal.setAttribute("opacity",Math.sin(t*Math.PI));
      el("face"+to).setAttribute("transform",`translate(0 ${-6*Math.sin(t*Math.PI)})`);
    });
    const line=el("message"+to);
    line.querySelector("text").textContent=message;
    await s.animate(.4,t=>{
      line.setAttribute("transform",`translate(${14*(1-t)} 0)`);
      line.setAttribute("opacity",t);
    });
  }
  return async()=>{
    phase(0);
    s.say("We start with the same payment rules.");
    await s.wait(1.6);
    await exchange(3,2,"Don’t retry the charge itself.");
    phase(1);
    await exchange(2,0,"Agreed. I’ll only edit retry().");
    await Promise.all([reveal("tests"),exchange(0,1,"Let’s keep 502 covered, too.")]);
    s.say("Nova writes the test while Atlas edits.");
    await Promise.all([reveal("edit"),reveal("assertion")]);
    await s.wait(1.7);
    phase(2);
    await exchange(0,1,"Tests pass. Iris, check payments?");
    await reveal("checks");
    await s.wait(1.5);
    phase(3);
    await exchange(1,2,"Verified. No change to charge().");
    await exchange(2,0,"Retry update ready for review.");
    await reveal("learned");
    s.say("Two tests passed. Payments stayed protected.","ok");
    await s.read();
  };
}

export function installPreview(s) {
  const windows=
    editor({})+group("zones",rect(246,291,330,128,14,"#202025")+
      label(268,334,"Landscape of Agents",24,ink,600)+tick(281,377)+label(306,385,"Zone saved",24,tones.ok),0)+
    flat(610,0,590,750,"#0f0f12")+
    rect(625,14,560,370,18,"#19191e")+
    dot(653,49,6)+dot(675,49,6,muted)+dot(697,49,6,line)+
    flat(720,28,444,42,"#303036",10)+center(942,56,"dashboard.agentslandscape.cloud",21)+
    label(653,123,"DataSea",32,ink,650)+label(1150,122,"Flows",24,muted,500,"end")+
    ["Checkout","Sign-in","Payouts"].map((name,i)=>{
      const y=182+73*i;
      return path(`M654 ${y-35}H1153`,line,1)+label(655,y+8,name,25)+
        group("flow"+i,dot(997,y,6,i===2?tones.bad:tones.ok)+label(1019,y+8,i===2?"Drifted":"Healthy",23,i===2?tones.bad:tones.ok),0);
    }).join("")+
    rect(625,400,560,336,18,"#141416")+
    icon("workspace",652,428,1)+label(706,457,"Crane CLI",29,ink,600)+
    path("M626 486H1184",line,1)+
    group("command",label(655,544,"$ ",26))+
    group("connected",tick(669,610)+label(698,619,"Signed rules verified",24,tones.ok),0)+
    group("hooks",tick(669,673)+label(698,682,"Claude Code hooks installed",24,tones.ok),0);
  const root=s.dashboard(`<svg viewBox="0 0 1200 750"><g data-key="install">${windows}</g></svg>`);
  const el=key=>root.querySelector(`[data-key="${key}"]`);
  const reveal=key=>s.animate(.42,t=>el(key).setAttribute("opacity",t));
  return async()=>{
    s.aim(.31,.34);
    s.say("Set a zone right inside VS Code.");
    el("ranges").innerHTML=zoneBand(stories.zones[0].select);
    await reveal("zones");
    await s.wait(1.75);
    s.aim(.87,.27);
    s.say("Check for drift in DataSea.");
    for(let i=0;i<3;i++) await reveal("flow"+i);
    await s.wait(1.25);
    s.aim(.85,.85);
    s.say("Connect your workspace with the Crane CLI.");
    const command="crane workspace setup --profile claude";
    await s.animate(1.35,t=>{
      el("command").querySelector("text").textContent="$ "+command.slice(0,Math.round(t*command.length));
    });
    await reveal("connected");
    await reveal("hooks");
    await s.read();
  };
}

function workspace(s,id,index){
  const chat=conversations[id];
  const scene=stories[id][index], {content,rowY,noteY}=panel(id,scene);
  const root=s.dashboard(`<svg viewBox="0 0 1200 750" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="VS Code and Landscape of Agents · ${scene.heading}">
    <g id="demo-frame">${editor(scene)}${index===0?testFile():""}${group("landscape",sidebar(id)+content+providerPanel(id,index),index===0?0:1)}
    ${group("popup","",0)}${cursor(463,392)}</g>
  </svg>`);
  const el=key=>root.querySelector(`[data-key="${key}"]`);
  const fade=(key,duration=.32)=>s.animate(duration,t=>el(key).setAttribute("opacity",t));
  const wait=seconds=>s.animate(seconds,()=>{});
  let x=463,y=392;
  async function click(tx,ty){
    const pointer=el("pointer"), circle=pointer.querySelector("circle");
    await s.animate(.55,t=>{
      const px=x+(tx-x)*t, py=y+(ty-y)*t;
      pointer.setAttribute("transform",`translate(${px} ${py})`);
      s.aim(px/1200,py/750);
    });
    x=tx;y=ty;
    await s.animate(.26,t=>{
      circle.setAttribute("r",6+22*t);
      circle.setAttribute("opacity",1-t);
    });
  }
  function region([first,last],pending=false){
    if(id==="zones" && !pending) return zoneBand([first,last]);
    const top=yLine(first)-20;
    return flat(203,top,406,(last-first+1)*26,pending?"#40404c":good)+
      flat(203,top,4,(last-first+1)*26,pending?ink:tones.ok)+
      (pending?"":label(594,top-6,id==="anchors"?"Anchor":id==="bricks"?"Brick":"Checkout",16,tones.ok,600,"end"));
  }
  el("ranges").innerHTML=(scene.saved||[]).map(range=>region(range)).join("");
  return async()=>{
    if(!index){
      await wait(1);
      await s.animate(.65,t=>{
        el("landscape").setAttribute("opacity",1);
        el("landscape").setAttribute("transform",`translate(${(1-t)*590} 0)`);
      });
    }
    if(!index){
      const input=el("prompt").querySelector("text");
      await s.animate(1.15,t=>{
        input.textContent=chat[1].slice(0,Math.round(chat[1].length*t))+(t<1?"▏":"");
      });
    }
    await fade("thinking",.2);
    if(scene.terminal && index) await fade("terminal");
    if(scene.compare){
      await fade("action");
      await click(1134,440);
    }
    if(scene.select){
      const [first,last]=scene.select;
      await click(218,yLine(first)-13);
      await s.animate(.72,t=>{
        const end=first+Math.round(t*(last-first));
        el("selection").innerHTML=region([first,end],true);
        y=yLine(end);x=218+t*241;
        el("pointer").setAttribute("transform",`translate(${x} ${y})`);
      });
      if(scene.popup){
        const top=y+14;
        el("popup").innerHTML=rect(307,top,280,55,9,"#323239","#75757d")+icon(id,324,top+14)+label(365,top+35,scene.popup,22);
        await fade("popup");await wait(.48);await click(539,top+30);
        el("popup").setAttribute("opacity",0);
      }
    }
    if(scene.scope) await click(scene.scope==="This task"?956:1135,145);
    if(scene.edit && (!scene.action || id==="network" || id==="report" || id==="zones")) await fade("edit");
    for(let i=0;i<scene.rows.length;i++){
      if(scene.graph && i===1) await fade("graph",.52);
      await fade("row"+i,scene.scan ? .56 : .33);
      if(scene.provider && i===0) await click(1142,rowY(0)+38);
      if(scene.scan || (scene.provider && i===0)) el("row"+i).insertAdjacentHTML("beforeend",tick(1148,rowY(i)+35));
    }
    if(scene.compare){
      await s.animate(.8,t=>el("landscape").querySelectorAll('[data-bar]').forEach(bar=>{
        bar.setAttribute("transform",`translate(${819*(1-t)} 0) scale(${t} 1)`);
      }));
    }
    if(scene.pick!==undefined){
      await click(1151,rowY(scene.pick)+26);
      await fade("picked");
    }
    if(scene.note){
      el("note").querySelectorAll("text").forEach((node,i)=>{ if(i) node.setAttribute("opacity",0); });
      await fade("note");
      await click(1105,noteY+18);
      const lines=[...el("note").querySelectorAll("text")].slice(1);
      const values=lines.map(line=>line.textContent);
      lines.forEach(line=>{line.textContent="";line.setAttribute("opacity",1);});
      await s.animate(1.3,t=>lines.forEach((line,i)=>{
        line.textContent=values[i].slice(0,Math.max(0,Math.ceil((t*lines.length-i)*values[i].length)));
      }));
    }
    if(scene.action && !scene.compare){
      await fade("action");
      await click(1134,440);
      if(scene.terminal && !index) await fade("terminal");
      if(scene.edit && el("edit").getAttribute("opacity")==="0") await fade("edit");
    }
    if(scene.graph){
      const back=scene.tone==="bad";
      el("graph").insertAdjacentHTML("beforeend",dot(back?1025:965,0,7,tones[scene.tone]));
      const pulse=el("graph").lastElementChild;
      await s.animate(.72,t=>pulse.setAttribute("cy",back?296-55*t:241+55*t));
      pulse.remove();
    }
    el("pointer").setAttribute("opacity",0);
    if(scene.select) el("selection").innerHTML=region(scene.select);
    if(scene.terminal) await fade("reply");
    s.say(scene.speech,scene.tone);
    await fade("result");
    if(scene.notify) for(let i=0;i<(id==="network"?3:1);i++) await fade("send"+i);
    el("thinking").setAttribute("opacity",0);
    await fade("answer",.42);
    await s.read();
  };
}
export const WORKFLOWS=Object.fromEntries(Object.keys(stories).map(id=>[id,{
  open:(s,index=0)=>workspace(s,id,index)
}]));

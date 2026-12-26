"use strict";

// The whole page shares one orthographic camera. Project the solids and their
// surface artwork together, so the diagrams still work without WebGL or a CDN.
(() => {
  const canvas = document.getElementById("world");
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) return;

  const background = getComputedStyle(document.documentElement).getPropertyValue("--night").trim();
  const chapters = [...document.querySelectorAll(".chapter")];
  const agents = [...document.querySelectorAll("[data-agent]")];
  const edits = [...document.querySelectorAll(".edits button")];
  const profile = document.querySelector("#profile");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const compact = matchMedia("(max-width: 800px), (max-height: 540px)");
  const logo = document.querySelector(".brand img");
  const collections = chapters.map(chapter => [...chapter.querySelectorAll(".choices > details")]);
  const systems = [...document.querySelectorAll("#os-tabs button")];
  const names = ["Choose an agent for setup", "Test an edit", "Select a product", "Explore a feature", "Inspect a check", "Choose an operating system"];
  const options = [
    agents.map(a => a.textContent.trim()),
    edits.map(e => e.textContent.trim()),
    ["Crane CLI", "VS Code", "DataSea"],
    collections[3].map(detail => detail.querySelector("summary").lastChild.textContent.trim()),
    ["Signatures", "File checks", "Evidence"],
    systems.map(tab => tab.textContent.trim()),
  ];
  const viewers = names.map(name => {
    const view = document.querySelector("#viewer").content.firstElementChild.cloneNode(true);
    view.querySelector(".object").setAttribute("aria-label", name);
    return view;
  });
  const selected = [-1,0,0,0,0,systems.findIndex(tab => tab.getAttribute("aria-selected")==="true")];
  const triggered = chapters.map(() => -10);
  let spread = 0, expanded = false;
  let time = 0, last = 0, paused = reduced.matches, frame = 0;
  let width, height, ratio, yaw, pitch, cs, sn, cp, sp;
  let turn = 0, tilt = 0, wantedTurn = 0, wantedTilt = 0;
  const tau = Math.PI * 2;
  const white = "#f6f6fa", green = "#79ecaf", red = "#ff7377";
  const clamp = (n, a = 0, b = 1) => Math.min(b, Math.max(a, n));
  const ease = n => (n = clamp(n), n * n * (3 - 2 * n));
  const alpha = (color, opacity) => color + Math.round(255 * clamp(opacity)).toString(16).padStart(2,"0");
  const project = (x, y, z) => [cs * x - sn * z, (sn * x + cs * z) * sp - y * cp];

  // Draw on a horizontal or vertical plane, including its foreshortening.
  function horizontal(x, y, z, draw, rotation = yaw) {
    ctx.save();
    const c = Math.cos(rotation), s = Math.sin(rotation);
    ctx.transform(c, s * sp, -s, c * sp, ...project(x, y, z));
    draw();
    ctx.restore();
  }
  function vertical(x, y, z, draw, rotation = yaw) {
    ctx.save();
    ctx.transform(Math.cos(rotation), Math.sin(rotation) * sp, 0, cp, ...project(x, y, z));
    draw();
    ctx.restore();
  }
  function gradient(x, y, u, v, ...colors) {
    const g = ctx.createLinearGradient(x,y,u,v);
    colors.forEach((color, i) => g.addColorStop(i / (colors.length - 1), color));
    return g;
  }
  function shade(fill, stroke, weight = 1) {
    if (fill) { ctx.fillStyle = fill; ctx.fill(); }
    if (stroke) { ctx.lineWidth = weight; ctx.strokeStyle = stroke; ctx.stroke(); }
  }
  function rect(x, y, w, h, r, fill, stroke, weight) {
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, r);
    shade(fill, stroke, weight);
  }
  function dot(x, y, r, fill, stroke, weight) {
    ctx.beginPath();
    ctx.arc(x, y, r, 0, tau);
    shade(fill, stroke, weight);
  }
  function line(points, color, thickness = 1) {
    ctx.beginPath();
    for (const [x,y] of points) ctx.lineTo(x,y);
    shade(null, color, thickness);
  }
  function label(text, x, y, size, color = white, align = "center") {
    ctx.fillStyle = color;
    ctx.font = "500 " + size + "px 'Geist Mono',Consolas,monospace";
    ctx.textAlign = align;
    ctx.fillText(text, x, y);
  }
  function glow(x, y, r, color, strength) {
    const g = ctx.createRadialGradient(x,y,0,x,y,r);
    g.addColorStop(0, alpha(color,strength));
    g.addColorStop(.32, alpha(color,strength * .38));
    g.addColorStop(1, alpha(color,0));
    ctx.fillStyle = g;
    ctx.fillRect(x-r,y-r,r*2,r*2);
  }
  function light(x, y, color, size = 1) {
    glow(x,y,19*size,color,.62);
    dot(x,y,3.2*size,color);
    dot(x,y,1.6*size,"white");
  }

  // Silhouette of a rounded extrusion. The facing edges and their highlights
  // change with the camera, independently of the artwork on the top face.
  function slab(x, y, z, w, d, h, r, type = "graphite", artwork) {
    const glass = type === "glass", metal = type === "metal";
    const [cx,cy] = project(x,y,z);
    const l = w/2, b = d/2, drop = h*cp;
    const points = [];
    for (let j=0; j<4; j++) {
      const u = (j===0 || j===3 ? 1 : -1)*(l-r), v = (j<2 ? 1 : -1)*(b-r);
      for (let k=0; k<=7; k++) {
        const angle = (j+k/7)*Math.PI/2;
        points.push(project(x + u + Math.cos(angle)*r, y, z + v + Math.sin(angle)*r));
      }
    }
    const left = Math.min(...points.map(p => p[0])), right = 2*cx-left;
    const side = gradient(left,0,right,0,...(metal
      ? ["#5c5c62","#e8e8ed","#939399","#46464a","#dfdfe3","#48484e","#202024","#9999a0","#e8e8ee"]
      : glass ? ["#a2a2ac99","#22222b99","#68686d99","#ededf3b0","#27272c95","#77777d95"]
      : ["#45454b","#1c1c21","#101013","#343439","#0d0d10","#17171a","#39393e"]));
    ctx.beginPath();
    // Fill the visible side faces as a strip, including the rounded corners.
    const start = points.findIndex(p => p[0] === left);
    const front = Array.from({ length: points.length/2 + 1 }, (_, i) => points[(start - i + points.length) % points.length]);
    for (const p of front) ctx.lineTo(...p);
    for (let i=front.length-1; i>=0; i--) ctx.lineTo(front[i][0],front[i][1]+drop);
    ctx.closePath();
    shade(side, "#ffffff49", .85);
    if (h > 6) {
      line(front.map(([u,v]) => [u,v+drop-2]),"#0000009c",1.3);
      line(front.map(([u,v]) => [u,v+2]),"#ffffff3f",1);
      const corner = front.reduce((a,b) => a[1]>b[1]?a:b);
      const shine = gradient(corner[0]-r,0,corner[0]+r,0,"#ffffff00","#ffffff6a","#ffffff00");
      line(front.map(([u,v]) => [u,v+drop*.48]),shine,drop*.86);
    }
    horizontal(x,y,z,() => {
      const top = glass ? gradient(-l,-b,l,b,"#b3b3be7a","#42424b99","#bcbcc240")
        : metal ? gradient(-l,-b,l,b,"#fafaff","#6c6c72","#dfdfe6","#73737b")
        : gradient(-l,-b,l,b,"#47474e","#27272d","#111115","#303036");
      rect(-l,-b,w,d,r,top,glass?"#ffffffbe":"#a2a2aa",1.4);
      rect(2-l,2-b,w-4,d-4,r-2,null,"#ffffff28",1);
      if (artwork) artwork();
    });
    const gleam = cx + Math.sin(time*1.4+y*.06)*w*.57;
    line(front,gradient(gleam-58,cy,gleam+58,cy,"#ffffff00","#ffffffef","#ffffff00"),1.65);
  }

  // Pulse packets along the same 3D route as their etched tracks.
  function signal(points, color, progress, weight = 1.6) {
    line(points,alpha(color,.32),weight);
    const n = points.length-1;
    const at = p => {
      const t = clamp(p)*n, i = Math.min(n-1,Math.floor(t));
      return points[i].map((a,k) => a + (points[i+1][k]-a)*(t-i));
    };
    for (let j=0; j<8; j++) {
      const t = progress - j*.021;
      if (t > 0) line([at(t),at(t-.022)],alpha(color,1-j/8),weight+1);
    }
    light(...at(progress),color,.9);
  }
  // The board moves with the camera, but its etched grid never changes.
  const tracks = new Path2D(), contacts = new Path2D();
  for (let i=-1200; i<=1200; i+=56) {
    tracks.moveTo(i,-1300); tracks.lineTo(i,1300);
    tracks.moveTo(-1300,i); tracks.lineTo(1300,i);
  }
  for (let i=-800; i<800; i+=112) for (let j=-800; j<800; j+=112) {
    contacts.rect(i-1.45,j-1.45,2.9,2.9);
  }
  function grid() {
    horizontal(0,0,0,() => {
      ctx.strokeStyle="#ffffff12";
      ctx.lineWidth=.85;
      ctx.stroke(tracks);
      ctx.fillStyle="#ffffff55";
      ctx.fill(contacts);
      for (let i=0; i<4; i++) {
        ctx.rotate(Math.PI/2);
        for (let j=0; j<9; j++) {
          const v = (j-4)*9, s = 365+Math.abs(j-4)*20;
          const route = [[0,v],[s,v],[s+108,v+108],[885,v+108]];
          line(route, j===4?"#ffffff70":"#ffffff20",j===4?1.8:1.1);
          if (j===3 || j===6) signal(route,white, (time*.31+i*.25+j*.13)%1,1.1);
          const branch = [[35,155+j*11],[140,155+j*11],[255,270+j*11],[700,270+j*11]];
          line(branch,"#ffffff25",1.1);
          if (j%3===1) dot(35,155+j*11,3,"#050506","#ffffff8a");
        }
      }
    });
  }

  // Four agent adapters around a three-layer signed policy processor.
  const marks = [
    new Path2D(document.querySelector("#claude path").getAttribute("d")),
    new Path2D(document.querySelector("#knot").getAttribute("d")),
    new Path2D(agents[2].querySelector("path").getAttribute("d") + agents[2].querySelectorAll("path")[1].getAttribute("d")),
    new Path2D(agents[3].querySelector("path").getAttribute("d")),
  ];
  function mark(index) {
    ctx.save();
    ctx.scale(1.72,1.72);
    ctx.strokeStyle = ctx.fillStyle = white;
    ctx.lineWidth = 2.15;
    for (let j=0; j<(index===1?3:1); j++) {
      ctx.translate(-16,-16);
      if (index===1 || index===2) ctx.stroke(marks[index]);
      else ctx.fill(marks[index]);
      ctx.translate(16,16);
      ctx.rotate(tau/3);
    }
    ctx.restore();
  }

  // Each visible part has a native control. The canvas and the controls use
  // the same projected coordinates, even while the user turns the board.
  function control(view, name, button = document.createElement("button")) {
    button.type = "button";
    button.className = "part";
    const caption = document.createElement("span");
    caption.textContent = name;
    button.replaceChildren(caption);
    view.querySelector(".object").append(button);
    return button;
  }
  const parts = options.map((labels,i) => labels.map((label,j) =>
    control(viewers[i], label, i===0 ? agents[j] : undefined)
  ));
  const core = control(viewers[0], "Explore layers");
  core.classList.add("core");
  const layers = ["Evidence","Signed rules","Context"].map(name => control(viewers[0],name));
  for (const layer of layers) layer.classList.add("layer");
  const display = control(viewers[5],"Copy setup commands");
  display.classList.add("screen");
  const shield = control(viewers[1],"Try the other edit");
  const lock = control(viewers[4],"Inspect next check");
  shield.classList.add("screen");
  lock.classList.add("screen");
  const panels = parts[2].map(button=>{
    const panel = control(viewers[2],button.textContent);
    panel.classList.add("screen");
    // The equivalent keys are already in the tab order.
    panel.tabIndex = -1;
    panel.addEventListener("click",()=>button.click());
    return panel;
  });
  document.querySelector(".agents").remove();

  let scale, originX, originY;
  const lit = button => button.matches(":hover,:focus-visible");
  function pin(button, u, v, w, h, captionOffset, skew = 0) {
    const x = originX + u*scale, y = originY + v*scale;
    const width = Math.max(44, w*scale), height = Math.max(44, h*scale);
    const style = button.style;
    style.width = width+"px";
    style.height = height+"px";
    style.transform = "translate3d("+(x-width/2)+"px,"+(y-height/2)+"px,0)"+(skew?" skewY("+Math.atan(skew)+"rad)":"");
    if(captionOffset != null) style.setProperty("--label",captionOffset*scale+"px");
  }
  // Position controls in rows on the actual board. Keep the orbit limited
  // so a labelled part cannot swing behind another one.
  function onBoard(u, v, angle = 0) {
    const c = Math.cos(yaw-angle), s = Math.sin(yaw-angle);
    const z = v/sp;
    return [c*u+s*z, c*z-s*u];
  }

  function chip(index,x,z,hot) {
    ctx.save();
    ctx.globalAlpha*=1-spread;
    const button = parts[0][index];
    const y = 30 + 5*Math.sin(time*2.1+index) + (hot?14:0);
    const [u,v] = project(x,y,z);
    pin(button,u,project(x,0,z)[1]+4,148,144,44);
    horizontal(x,0,z,() => glow(0,0,124,"#000000",1));
    slab(x,7,z,105,105,7,16);
    slab(x,y-7,z,94,94,5,13,"metal");
    slab(x,y,z,104,104,10,15,"graphite",() => {
      rect(-47,-47,94,94,12,hot?"#ffffff18":null,hot?white:"#ffffff33",1.4);
      ctx.rotate(-.6);
      mark(index);
    });
    if (hot) glow(u,v,93,white,.22);
    ctx.restore();
  }
  function emblem(size) {
    if(!logo.naturalWidth) return;
    ctx.save();
    ctx.rotate(-.64);
    ctx.shadowColor="#000";
    ctx.shadowOffsetY=3;
    ctx.shadowBlur=4;
    ctx.drawImage(logo,-size/2,-size/2,size,size);
    ctx.restore();
  }

  function processor() {
    const narrow = compact.matches;
    const outer = narrow ? 269 : 469;
    const inner = narrow ? 247 : 294;
    const offset = narrow ? 115 : 86;
    const angle = turn*.1+Math.sin(time*.8)*.023;
    const ports = [[-outer,-offset],[ -inner,offset],[inner,offset],[outer,-offset]];
    const gap = 34 + spread*44 + Math.sin(time*1.95)*6;
    const rise = 1-ease(time/.95);
    const lid = 79+2*gap+rise*104+spread*18;
    const order = ports.map(([u,v],i) => {
      const [x,z] = onBoard(u,v,angle);
      return {x,z,i,depth:x*sn+z*cs};
    });
    ctx.save();
    ctx.globalAlpha*=1-spread;
    for (const {x,z,i} of order) {
      const color = i===3 ? red : i===0 ? green : white;
      const track = [];
      const [u,v] = project(x,0,z);
      const dir = Math.sign(u);
      for(let j=-3; j<=3;j++) {
        const dy = j*6;
        const route = [[dir*84,dy],[dir*(Math.abs(u)-Math.abs(v)-48),dy],[u-dir*48,v+dy],[u,v+dy]];
        line(route, "#ffffff50", 1.2);
        if(j===0) track.push(...route);
      }
      if(i%2===0) track.reverse();
      signal(track,color,(time*.58+.25*i)%1,2.5);
      if(lit(parts[0][i]) || selected[0]===i) line(track,"#ffffffc0",2);
    }
    ctx.restore();
    for (const {x,z,i,depth} of order) if (depth<0 && spread<.995) chip(i,x,z,lit(parts[0][i]) || selected[0]===i);
    if (lit(core)) glow(0,-50,222,white,.22);
    horizontal(0,0,0,() => {
      glow(0,0,308,"#000000",1);
      for (let i=0; i<4; i++) {
        ctx.rotate(Math.PI/2);
        for (let n=-12; n<=12; n++) rect(116,n*8-1.8,25,3.6,1,"#b4b4bc");
      }
    });
    slab(0,16,0,261,261,16,23);
    slab(0,22,0,242,242,6,19,"metal");
    for (let i=0; i<3; i++) {
      const y = 42+i*gap + rise*(i*36);
      for (const x of [-88,88]) for (const z of [-88,88]) {
        const path=[project(x,y,z),project(x,i<2?y+gap:lid,z)];
        signal(path,white,(time*1.15+i*.3+x/50+z+100)%1,1.2);
      }
      slab(0,y,0,233,233,11,18,i===1?"glass":"graphite",() => {
        for(let j=0;j<4;j++) {
          ctx.rotate(Math.PI/2);
          for(let k=-9;k<=9;k++) {
            const v = k*9;
            line([[v,110],[v,87],[v*.65,62]],"#eeeeff78",1.1);
          }
        }
        rect(-60,-60,120,120,10,"#0a0a0c","#aaaab2");
        label(["EVIDENCE","POLICY","CONTEXT"][i],0,4,14);
      });
    }
    slab(0,lid-20,0,211,211,7,16,"metal");
    slab(0,lid,0,222,222,21,20,"graphite",() => {
      rect(-103,-103,206,206,15,gradient(-95,-92,74,112,"#696970","#29292e","#141417","#09090b","#2a2a30"),"#050506",2);
      rect(-99,-99,198,198,14,null,"#ffffff50");
      for (let j=0;j<4;j++) {
        ctx.rotate(Math.PI/2);
        dot(88,88,3,"#0b0b0c","#ffffff80");
        for(let k=-6;k<=6;k++) rect(k*6-1,87,2,5,1,"#ffffff63");
      }
      emblem(138);
    });
    for (const {x,z,i,depth} of order) if (depth>=0 && spread<.995) chip(i,x,z,lit(parts[0][i]) || selected[0]===i);
    pin(core,0,-50,260,260,181);
    if (spread>.2) {
      ctx.save();
      ctx.globalAlpha*=ease((spread-.2)/.8);
      layers.forEach((layer,i)=>{
        const side=i===1?-1:1;
        const y=-(42+i*gap)*cp+19;
        const x=side*119, end=side*(compact.matches?212:235);
        line([[x,y],[side*164,y],[end,y-24]],lit(layer)?white:"#ffffff99",1.4);
        light(x,y,white,.85);
        pin(layer,end,y-24,166,52);
      });
      ctx.restore();
    }
  }

  // A scan ring and a three-dimensional shield show the decision in the edit demo.
  function pedestal(color) {
    slab(0,18,0,340,340,18,35);
    slab(0,25,0,320,320,7,30,"metal");
    slab(0,38,0,333,333,13,32,"graphite",() => {
      for(let r=95; r<=150; r+=9) dot(0,0,r,null,alpha(color,r===122?.67:.2),1.4);
      for(let j=0; j<60; j++) {
        ctx.rotate(tau/60);
        rect(130,-1.5,j%5===0?16:7,3,1,alpha(white,.6));
      }
    });
    horizontal(0,39,0,()=>glow(0,0,200,color,.29));
  }
  function orbit(y,r,color,front) {
    // Split the orbit in half for occlusion by the solid in its centre.
    horizontal(0,y,0,() => {
      const angle = front ? 0 : Math.PI;
      ctx.beginPath();
      ctx.arc(0,0,r,angle,angle+Math.PI);
      shade(null,alpha(color,.4),1.35);
      const a = (time*1.72+y*.01)%tau;
      if (front === (a<Math.PI)) light(Math.cos(a)*r,Math.sin(a)*r,color,1.3);
    },0);
  }
  function gate() {
    const allow = selected[1]===1, color = allow ? green : red;
    const y = 238 + Math.sin(time*2)*15, scan = 60+330*((time*.37)%1);
    const swivel = Math.sin(time*1.2)*.2;
    pin(shield,0,-y*cp,220,222);
    pedestal(color);
    orbit(scan,179,color,false);
    const outline = new Path2D("M0 -137 Q58 -104 125 -95 L125 -6 Q126 97 0 149 Q-126 97 -125 -6 L-125 -95 Q-58 -104 0 -137Z");
    for(let z=-22; z<=0; z+=2) {
      vertical(0,y,z,() => {
        ctx.fillStyle=gradient(-120,-120,88,109,"#222226","#a9a9ae","#18181c","#79797d","#111115");
        ctx.fill(outline);
        ctx.lineWidth=2;
        ctx.strokeStyle="#ffffff66";
        ctx.stroke(outline);
        if (z) return;
        ctx.fillStyle=gradient(-120,-120,102,92,"#636369","#25252a","#101013","#3d3d43");
        ctx.fill(outline);
        ctx.scale(.91,.91);
        ctx.strokeStyle=color;
        ctx.stroke(outline);
        glow(0,0,144,color,.26);
        ctx.lineCap="round";
        if(allow) line([[-54,-2],[-13,39],[62,-43]],color,15);
        else for(const sign of [-1,1]) line([[-42,-42*sign],[42,42*sign]],color,15);
      },yaw+swivel);
    }
    orbit(scan,179,color,true);
    for (const dir of [-1,1]) {
      const x=dir*210;
      const pass = dir===-1 || allow;
      signal([project(x*1.65,45,0),project(x,45,0),project(x*.58,45,0)].sort((a,b)=>a[0]-b[0]),
        pass?color:"#65656a",pass?time*.64%1:0);
    }
  }

  function terminal(content) {
    const rows = ["$ crane init","$ crane checkpoint baseline","$ crane agent install --profile "+profile.value];
    if (content==="cli") rows.splice(0,3,"$ crane validate","  Signed registry verified","$ crane test .","  2 of 2 rules passed","$ crane scope audit");
    const n = Math.floor(((time*.29)%1)*(rows.length+1));
    rows.forEach((text,i) => {
      label(text,-177,-47+i*32,content==="cli"?15:13,i%2===1&&content==="cli"?green:"#dddde1","left");
      if(i===n && Math.sin(time*8)>0) rect(-191,-58+i*32,4,13,1,white);
    });
    if(content!=="cli") label("→ "+document.querySelector("#install-caption").textContent,-177,73,14,green,"left");
  }

  function screen(x,y,z,rotation,title,content,zoom = 1) {
    const w = 420*zoom, h = 252*zoom;
    // Chamfered bezel and recessed display.
    for (const offset of [-14,-12,-9,-6,-3,0]) {
      vertical(x,y,z+offset,() => {
        rect(-w/2,-h/2,w,h,17,offset===0?"#222226":"#55555b",offset===0?"#dbdbde":"#ffffff90",1);
        if (offset!==0) return;
        ctx.scale(zoom,zoom);
        rect(-202,-118,404,236,12,gradient(-200,-120,193,107,"#252529","#09090b","#151519"),"#070708",2);
        for(let j=0; j<3; j++) dot(-179+j*12,-97,3.25,"#99999f");
        label(title,0,-93,12);
        line([[-202,-77],[202,-77]],"#444449");
        content();
        const shine = -390+(time*.25%1)*850;
        rect(-202,-118,404,236,12,gradient(shine-90,-118,shine+80,-40,"#ffffff00","#ffffff13","#ffffff00"));
      },rotation);
    }
  }
  function editor() {
    ["policy payments {","  preserve K7M2P9RX;","  target 4QZ8M2LD","    change_type logical_bn;","}"].forEach((text,i)=>{
      if (i===1 || i===2) rect(-160,-57+i*31,338,30,4,alpha(i===1?red:green,.13));
      label(String(i+1),-182,-37+i*31,13,"#88888e");
      label(text,-150,-37+i*31,15,white,"left");
    });
  }
  function dashboard() {
    const pts=[[-141,16],[-65,-32],[42,-32],[132,16],[25,63],[-70,63]];
    for(const i of [0,1,2,3,4,5]) {
      const [x,y]=pts[i];
      signal([pts[i],pts[(i+1)%pts.length]],i===1?green:white,(time*.5+.17*i)%1);
      dot(x,y,19,"#222226","#909097",1.5);
      dot(x,y,7,i===1?green:white);
    }
  }
  function platform() {
    const index=selected[2];
    const screens=[["Crane CLI",()=>terminal("cli")],["VS Code  /  payments.crane",editor],["DataSea  /  Flows",dashboard]];
    pedestal(white);
    for(let i=2; i>=0; i--) {
      const n=(index+i)%3;
      const [title,draw]=screens[n];
      const x=45-i*64, y=192+i*36+Math.sin(1.55*time+i)*10, z=74-i*102;
      screen(x,y,z,yaw,title,draw);
      const panel=panels[n];
      // Project the screen corners so the back displays only capture
      // clicks on their visible faces.
      pin(panel,...project(x,y,z),420*cs,252*cp,null,sn*sp/cs);
      panel.style.zIndex=String(3-i);
    }
  }

  function network() {
    const nodes = parts[3].map((button,i) => {
      const a = i*tau/5 + Math.sin(time*.62)*.08 + turn*.19;
      const [x,z] = onBoard(Math.sin(a)*231,-Math.cos(a)*189+(i===0?64:0));
      const hot = selected[3]===i || lit(button);
      const y=60+Math.sin(time*2+i)*11+(hot?21:0);
      return {button,x,z,y,hot,i,depth:-Math.cos(a)};
    });
    const node = ({button,x,y,z,i,hot}) => {
      slab(x,y-12,z,94,94,9,15,hot?"metal":"glass");
      slab(x,y,z,110,110,15,18,"graphite",() => {
        ctx.rotate(-yaw);
        label("0"+(i+1),0,10,33,hot?green:white);
      });
      const [u,v] = project(x,y,z);
      pin(button,u,project(x,60,z)[1]+(i===0?-16:29),157,152,i===0?61:40);
      if (hot) glow(u,v,112,green,.25);
    };
    for(const {x,y,z,i,hot} of nodes) {
      const next = nodes[(i+1)%nodes.length];
      signal([project(0,24,0),project(x*.74,24,z*.74),project(x,24,z),project(x,y-15,z)],hot?green:white,(time*.54+i*.17)%1,2.3);
      line([project(x,24,z),project(next.x,24,next.z)],"#ffffff48",1.3);
    }
    nodes.sort((a,b)=>a.depth-b.depth);
    for(const item of nodes) if(item.depth<0) node(item);
    slab(0,89,0,146,146,63,20);
    slab(0,103,0,156,156,13,22,"metal");
    slab(0,135+Math.sin(time*2)*9,0,157,157,20,21,"graphite",()=>emblem(98));
    for(const item of nodes) if(item.depth>=0) node(item);
  }

  function vault() {
    const y=169+Math.sin(time*1.8)*13, index=selected[4];
    pin(lock,...project(0,y,44),254,180);
    pedestal(white);
    const ring=83+index*86+Math.cos(time*2)*14;
    orbit(ring,199,white,false);
    vertical(0,y+111,0,()=>{
      ctx.beginPath();
      ctx.moveTo(-82,52);
      ctx.lineTo(-82,-16);
      ctx.arc(0,-16,82,Math.PI,2*Math.PI);
      ctx.lineTo(82,52);
      for (let j=0;j<3;j++) {
        ctx.strokeStyle=gradient(-96+j*7,-23,59,45,"#84848b","#fbfbff","#35353b","#8f8f95","#eeeef0","#67676c");
        ctx.lineWidth=36-j*11;
        ctx.stroke();
      }
    });
    for (let z=-44; z<=44; z+=4) {
      vertical(0,y,z,()=>{
        rect(-143,-94,286,188,27,gradient(-143,-94,140,110,"#c6c6c9","#303035","#141419","#070709","#39393d"),"#ffffff5c");
        if(z<44) return;
        rect(-137,-88,274,176,23,gradient(-134,-87,127,89,"#63636b","#232327","#0d0d10","#24242a"),"#9999a2");
        for(let i=0; i<3;i++) dot(0,0,45+i*10,null,i===index?green:"#7b7b82",i===index?3:1);
        ctx.rotate(time);
        for(let j=0;j<24;j++) {
          ctx.rotate(tau/24);
          rect(49,-1,11,2,1,"#afafb6");
        }
        ctx.rotate(-time);
        dot(0,-7,15,"#08080b","#88888d",2);
        rect(-6,-6,12,34,2,"#08080b");
        for (const n of [-1,1]) for (const k of [-1,1]) dot(n*113,k*65,4,"#09090b","#98989e");
      });
    }
    orbit(ring,199,white,true);
  }

  function laptop() {
    slab(0,29,0,440,289,21,18,"metal",()=>{
      rect(-214,-139,428,278,14,"#222227");
      for(let j=0;j<6;j++) for(let i=0;i<15;i++) {
        const key = j===5 && i===4;
        if(j===5 && i>4 && i<11) continue;
        const x=-196+i*26.3, y=-120+j*27;
        rect(x,y,key?180:23,23,4,"#0a0a0b","#626268");
        if (!key) rect(x+6,y+7,4,3,1,(i+j*15)===Math.floor(time*18)%90?green:"#aaaaaf");
      }
      rect(-74,48,148,77,9,"#1b1b1f","#616169");
    });
    screen(0,175+Math.sin(time*1.5)*4,-134,yaw,"Terminal  /  Crane",()=>terminal("setup"),1.045);
    signal([project(-130,17,145),project(0,17,145),project(130,17,145)],green,time*.3%1);
  }

  // The key faces use the same symbols as the panels they operate.
  function symbol(scene, i, color) {
    ctx.lineCap = ctx.lineJoin = "round";
    const stroke = points => line(points,color,4.5);
    if(scene===1) {
      if(i===0) {
        stroke([[-15,-15],[15,15]]);
        stroke([[15,-15],[-15,15]]);
      } else stroke([[-19,-1],[-5,13],[20,-14]]);
    } else if(scene===2 && i===1) {
      stroke([[-13,-13],[-24,0],[-13,13]]);
      stroke([[13,-13],[24,0],[13,13]]);
      stroke([[-5,18],[5,-18]]);
    } else if(scene===2 && i===2) {
      for(const x of [-19,3]) for(const y of [-19,3]) rect(x,y,16,16,3,color);
    } else if(scene===4) {
      label("0"+(i+1),0,11,35,color);
    } else if(i===0) {
      stroke([[-18,-14],[-5,-1],[-18,12]]);
      stroke([[0,13],[18,13]]);
    } else if(i===1) {
      rect(-8,-8,16,16,1,null,color,4);
      for(let j=0;j<4;j++){
        ctx.rotate(Math.PI/2);
        rect(8,8,13,13,5,null,color,4);
      }
    } else {
      for(const x of [-20,2]) for(const y of [-20,2]) rect(x,y,18,18,0,color);
    }
  }
  function keys(index, offset) {
    parts[index].forEach((button,i,buttons) => {
      const active = selected[index]===i, hover = lit(button);
      const color = index===1 ? (i===0 ? red : green) : white;
      const u = (i-(buttons.length-1)/2)*(index===1 ? 260 : 184);
      const [x,z] = onBoard(u,241-offset,turn*.11);
      const [a,b] = project(x,0,z);
      const y = button.matches(":active") ? 19 : hover ? 43 : active ? 35 : 29;
      const p = project(x,y,z);
      signal([[0,95-offset*.35],[a*.68,b-71],[a,b-33],[a,b]],active?color:"#65656a",(time*.7+i*.25)%1,active?2:1);
      horizontal(x,0,z,()=>glow(0,0,103,"#000000",1));
      slab(x,9,z,110,110,8,17);
      slab(x,y-7,z,99,99,7,15,"metal");
      slab(x,y,z,107,107,11,16,"graphite",()=>{
        const ink = active || hover ? color : "#b6b6bd";
        rect(-49,-49,98,98,13,active?alpha(color,.13):null,active?color:"#ffffff55",2);
        ctx.rotate(-yaw);
        ctx.scale(1,Math.min(1.55,.9/sp));
        symbol(index,i,ink);
      });
      pin(button,a,b,148,148,39);
      if(active || hover) glow(...p,88,color,.2);
    });
  }

  const models = [processor,gate,platform,network,vault,laptop];
  // Camera stops are yaw, elevation, and the height of the focal point.
  const stops = [[.74,.61,0],[.34,.4,97],[-.33,.36,110],[.63,.56,25],[-.37,.35,100],[.37,.45,62]];
  let current = -1;
  function scene(index, box, travel) {
    const hero = index===0, small = compact.matches;
    const [angle, elevation, focus] = stops[index];
    const entry = paused ? 0 : 1-ease((time-triggered[index])/.52);
    const pan = paused ? 0 : travel*.38 + Math.sin(time*.82+index)*.115;
    yaw = angle + turn*(hero || index===3 ? .76 : .48) + pan - entry*.23;
    pitch = clamp(elevation+tilt+.12*Math.abs(travel)+.033*Math.sin(time*1.25),.25,.94);
    cs = Math.cos(yaw); sn=Math.sin(yaw);
    cp = Math.cos(pitch); sp=Math.sin(pitch);

    const h = box.height-58;
    const fit = hero
      ? Math.min(box.width/(small?729:1160),h/(small?565:436))
      : Math.min(box.width/680,h/656);
    const offset = focus+(hero?spread*42:0);
    const cx = box.x+box.width*.5, cy = box.y+h*(hero?.57:.49);
    scale = Math.max(.1,fit*(1-.12*Math.abs(travel))*(hero?1-spread*.085:1));
    originX = cx-box.x;
    originY = cy-box.y+(offset-entry*27)*scale;
    const top = box.y-(hero ? 85 : 0);
    const left = hero || small ? 0 : Math.max(0,box.x-169);
    ctx.save();
    ctx.beginPath();
    ctx.rect(left,top,width-left,box.bottom-top);
    ctx.clip();
    ctx.save();
    ctx.translate(cx,cy);
    ctx.scale(scale,scale);
    glow(0,-46,hero?619:474,"#76767d",.18);
    ctx.translate(0,offset);
    ctx.lineJoin="round";
    grid();
    // Only the main object responds to a key press. The keys stay put.
    ctx.save();
    ctx.translate(0,entry*-27);
    models[index]();
    ctx.restore();
    originY += entry*27*scale;
    if(index!==0 && index!==3) keys(index,offset);
    if(index===5) pin(display,...project(0,175,-134),440*cs,263*cp,null,sn*sp/cs);
    ctx.restore();

    const clear = background+"00";
    const r = Math.max(1, fit*(hero?885:555));
    const vignette=ctx.createRadialGradient(cx,cy,.61*r,cx,cy,r);
    vignette.addColorStop(0,clear);
    vignette.addColorStop(1,background);
    ctx.fillStyle=vignette;
    ctx.fillRect(left,top,width-left,box.bottom-top);
    ctx.fillStyle=gradient(0,top,0,box.bottom,background,clear,clear,clear,clear,clear,background);
    ctx.fillRect(left,top,width-left,box.bottom-top);
    if(!hero && !small) {
      ctx.fillStyle=gradient(left,0,box.x+36,0,background,clear);
      ctx.fillRect(left,top,box.x+36-left,box.bottom-top);
    }
    ctx.restore();
  }

  function draw(now) {
    frame = 0;
    if(document.hidden) return;
    const dt = Math.min((now-last)/1000,.07);
    last = now;
    if(!paused) time += dt;
    const smoothing = paused ? 1 : 1 - Math.exp(-dt*12);
    turn += (wantedTurn-turn)*smoothing;
    tilt += (wantedTilt-tilt)*smoothing;
    spread += (Number(expanded)-spread)*smoothing;
    ctx.fillStyle=background;
    ctx.fillRect(0,0,width,height);
    const small = compact.matches;
    const header = document.querySelector(".header").offsetHeight;
    const middle = (height+header)/2;
    const positions = chapters.map(chapter=>chapter.getBoundingClientRect());
    const boxes = viewers.map(view=>view.getBoundingClientRect());
    const next = positions.findIndex(box=>box.bottom>middle);
    const index = next<0?chapters.length-1:next;
    if (index!==current) {
      current=index;
      for (const a of document.querySelectorAll(".navigation a")) {
        if(a.hash==="#"+chapters[index].id) a.setAttribute("aria-current","location");
        else a.removeAttribute("aria-current");
      }
    }
    let visible = false;
    positions.forEach((box,i)=>{
      if(box.bottom<0 || box.top>height) return;
      const rect = boxes[i];
      const t = paused ? 0 : clamp((middle-rect.top-rect.height/2)/height,-.75,.75);
      if(rect.bottom>header && rect.top<height) {
        visible = true;
        scene(i,rect,i===0 ? (paused ? 0 : clamp((header-box.top)/height)) : t);
      }
      const copy=chapters[i].querySelector(".copy");
      const angle = i===0 ? -clamp((header-box.top)/height) : t;
      if(!small && !paused && Math.abs(angle)>.02) {
        copy.style.transform = "perspective(1400px) translateZ("+(-Math.abs(angle)*200)+"px) rotateX("+(angle*18)+"deg) rotateY("+(angle*8)+"deg)";
      } else if(copy.style.transform) copy.style.transform="";
    });
    if(!paused && visible) request();
  }
  function request() {
    if(!frame && !document.hidden) frame=requestAnimationFrame(draw);
  }
  function resize() {
    width = document.documentElement.clientWidth;
    height = innerHeight;
    ratio = Math.min(devicePixelRatio || 1, 2, Math.sqrt(4000000/(width*height)));
    canvas.width = Math.round(width*ratio);
    canvas.height = Math.round(height*ratio);
    ctx.setTransform(ratio,0,0,ratio,0,0);
    request();
  }
  function placeViews() {
    chapters.forEach((chapter,i)=>{
      const before=chapter.querySelector(".example,.choices,.install .panel");
      if(compact.matches && before) before.before(viewers[i]);
      else chapter.append(viewers[i]);
    });
    resize();
  }
  function motion(value) {
    paused=value;
    if (paused) {
      time=Math.max(time,1);
      triggered.fill(-10);
    }
    document.documentElement.classList.toggle("still",paused);
    for(const button of document.querySelectorAll(".motion")) {
      button.classList.toggle("paused",paused);
      button.title=paused?"Play animation":"Pause animation";
      button.setAttribute("aria-label",button.title);
    }
    request();
  }

  function highlight(i,choice) {
    selected[i]=choice;
    parts[i].forEach((button,j)=>button.setAttribute("aria-pressed",String(j===choice)));
    if(i===1) shield.firstChild.textContent="Try “"+options[i][1-choice]+"”";
    if(i===4) lock.firstChild.textContent="Inspect "+options[i][(choice+1)%3].toLowerCase();
    if (!paused) triggered[i]=time;
    request();
  }
  function separate(on) {
    expanded=on;
    core.setAttribute("aria-expanded",String(on));
    core.firstChild.textContent=on?"Close layers":"Explore layers";
    for(const agent of agents) agent.hidden=on;
    for(const layer of layers) layer.hidden=!on;
    request();
  }
  function togglePanel(i,j) {
    collections[i].forEach((detail,k)=>{detail.open=j===k;});
    highlight(i,j);
  }
  function updateAgent() {
    highlight(0,profile.selectedIndex);
    document.querySelector(".selection").textContent="Setting up "+profile.selectedOptions[0].textContent;
  }
  function updateSystem() {
    highlight(5,systems.findIndex(tab=>tab.getAttribute("aria-selected")==="true"));
  }
  // Keep the result and its control together on shorter screens.
  function reveal(element) {
    const rect = element.getBoundingClientRect();
    if(rect.bottom>height || rect.top<document.querySelector(".header").offsetHeight)
      element.scrollIntoView({block:"nearest"});
  }
  function visit(id) {
    const chapter=document.getElementById(id);
    if(location.hash==="#"+id) chapter.scrollIntoView();
    else location.hash=id;
    const heading=chapter.querySelector("h2");
    heading.tabIndex=-1;
    heading.focus({preventScroll:true});
  }
  parts.forEach((buttons,i)=>{
    highlight(i,selected[i]);
    buttons.forEach((button,j)=>{
      button.addEventListener("click",()=>{
        if (i===0) {
          profile.value=button.dataset.agent;
          profile.dispatchEvent(new Event("change"));
          visit("get");
        } else if(i===1) {
          edits[j].click();
          reveal(document.getElementById(edits[j].getAttribute("aria-controls")));
        } else if(i===5) {
          systems[j].click();
          reveal(document.querySelector(".install-head"));
        } else {
          togglePanel(i,j);
          reveal(collections[i][j]);
        }
      });
    });
  });
  profile.addEventListener("change",updateAgent);
  edits.forEach((button,i)=>button.addEventListener("click",()=>highlight(1,i)));
  collections.forEach((choices,i)=>choices.forEach((detail,j)=>{
    detail.addEventListener("toggle",()=>{
      if(detail.open) highlight(i,j);
      else if(!choices.some(d=>d.open)) parts[i].forEach(button=>button.setAttribute("aria-pressed","false"));
    });
  }));
  core.addEventListener("click",()=>separate(!expanded));
  shield.addEventListener("click",()=>parts[1][1-selected[1]].click());
  lock.addEventListener("click",()=>parts[4][(selected[4]+1)%3].click());
  layers.forEach((button,j)=>{
    const [id,choice] = [["trust",2],["why",0],["products",1]][j];
    button.setAttribute("aria-label",button.textContent+" — "+document.getElementById(id).querySelector(".eyebrow").textContent.split("/").pop().trim());
    button.addEventListener("click",()=>{
      if(id==="why") edits[choice].click();
      else togglePanel(id==="trust"?4:2,choice);
      visit(id);
    });
  });
  display.addEventListener("click",()=>document.querySelector('[data-copy="setup-code"]').click());
  document.querySelector("#os-tabs").addEventListener("click",updateSystem);
  document.querySelector("#os-tabs").addEventListener("keydown",updateSystem);

  function rotate(y,p) {
    wantedTurn=clamp(y,-1,1);
    wantedTilt=clamp(p,-.26,.29);
    request();
  }
  function reset() {
    rotate(0,0);
    separate(false);
  }
  for (const panel of document.querySelectorAll(".copy > .panel,.choices")) {
    panel.addEventListener("pointermove",event=>{
      if(paused || event.pointerType!=="mouse") return;
      const r=panel.getBoundingClientRect();
      panel.style.setProperty("--rx", (0.5-(event.clientY-r.y)/r.height)*5+"deg");
      panel.style.setProperty("--ry", ((event.clientX-r.x)/r.width-0.5)*6+"deg");
    });
    panel.addEventListener("pointerleave",()=>{
      panel.style.removeProperty("--rx");
      panel.style.removeProperty("--ry");
    });
  }
  viewers.forEach(view=>{
    const object=view.querySelector(".object");
    let drag, moved = false;
    object.addEventListener("pointerdown",event=>{
      if(!event.isPrimary || event.button!==0) return;
      moved=false;
      drag={x:event.clientX,y:event.clientY,turn,tilt,id:event.pointerId};
      request();
    });
    object.addEventListener("pointermove",event=>{
      if (!drag || event.pointerId!==drag.id) return;
      const dx=event.clientX-drag.x, dy=event.clientY-drag.y;
      if (!moved && Math.hypot(dx,dy)>7) {
        moved=true;
        object.setPointerCapture(event.pointerId);
      }
      if (moved) rotate(drag.turn-dx/object.clientWidth*3.25,drag.tilt+dy/object.clientHeight*.91);
    });
    const stop = ()=>{drag=null;request();};
    object.addEventListener("pointerup",stop);
    object.addEventListener("pointercancel",stop);
    object.addEventListener("lostpointercapture",stop);
    object.addEventListener("pointerleave",()=>{if(!moved)stop();});
    object.addEventListener("click",event=>{
      if (moved && event.detail) event.stopPropagation();
    },true);
    for (const name of ["focusin","focusout","pointerover","pointerout"]) object.addEventListener(name,request);
    object.addEventListener("keydown",event=>{
      const delta={ArrowLeft:[.16,0],ArrowRight:[-.16,0],ArrowUp:[0,-.06],ArrowDown:[0,.06]}[event.key];
      if (delta) rotate(wantedTurn+delta[0],wantedTilt+delta[1]);
      else if(event.key==="Home" || event.key==="Escape") reset();
      else return;
      event.preventDefault();
    });
    view.querySelector(".reset").addEventListener("click", reset);
    view.querySelector(".motion").addEventListener("click",()=>motion(!paused));
  });
  compact.addEventListener("change",placeViews);
  reduced.addEventListener("change",()=>motion(reduced.matches));
  addEventListener("scroll",request,{passive:true});
  addEventListener("resize",resize);
  document.addEventListener("visibilitychange",request);
  logo.addEventListener("load", request);
  const observer=new ResizeObserver(request);
  for (const chapter of chapters) observer.observe(chapter);
  placeViews();
  separate(false);
  motion(paused);
})();

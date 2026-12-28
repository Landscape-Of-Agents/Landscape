// A landmark and its tabletop model use the same local coordinates. Geometry is
// baked into the city's material batches, so details don't add draw calls.
import * as THREE from "./vendor/three/three.module.min.js";
import { RoundedBoxGeometry } from "./vendor/three/addons/geometries/RoundedBoxGeometry.js";

const PI = Math.PI, UP = new THREE.Vector3(0,1,0);
const point = (p) => new THREE.Vector3(...p);
const circle = (r,y,a) => [r*Math.cos(a),y,r*Math.sin(a)];

export function landmark(id, origin, scale, palette) {
  const { shell, glass, edge, light, dark, paths } = palette;
  const put = (material, geometry, p) => {
    geometry.scale(scale,scale,scale);
    material.add(geometry, ...p.map((n,i)=>origin[i]+n*scale));
  };
  const block = (mat,p,w,h,d,angle=0,round=0) => {
    const g=round ? new RoundedBoxGeometry(w,h,d,1,round) : new THREE.BoxGeometry(w,h,d);
    put(mat,g.rotateY(angle),p);
  };
  const disc = (mat,p,r,h,top=r) => put(mat,new THREE.CylinderGeometry(top,r,h,36),p);
  const orb = (mat,p,r) => put(mat,new THREE.SphereGeometry(r,18,12),p);
  const ring = (mat,p,r,w,tilt=PI/2,turn=0) => {
    put(mat,new THREE.TorusGeometry(r,w,8,48).rotateX(tilt).rotateY(turn),p);
  };
  const beam = (mat,a,b,r) => {
    const from=point(a), to=point(b), axis=to.clone().sub(from);
    const g=new THREE.CylinderGeometry(r,r,axis.length(),10);
    g.applyQuaternion(new THREE.Quaternion().setFromUnitVectors(UP,axis.normalize()));
    put(mat,g,from.lerp(to,.5).toArray());
  };
  function route(pts) {
    const curve=new THREE.CatmullRomCurve3(pts.map(p=>point(p).multiplyScalar(scale).add(point(origin))));
    paths.push({curve,scale,id});
  }
  function hub(p,r=1.7) {
    orb(shell,p,r);
    ring(edge,p,r,.18);
    ring(light,p,r+.13,.06);
    const [x,y,z]=p;
    orb(glass,[x,y,z+r*.8],r*.48);
    orb(light,[x,y,z+r*1.24],r*.12);
  }
  // A common service deck, with a recessed bearing for the structure above.
  disc(dark,[0,.7,0],5.4,1.4,4.7);
  ring(light,[0,1.3,0],4.8,.075);
  disc(edge,[0,1.65,0],4.4,.45);
  disc(glass,[0,2.3,0],3.9,1.1,3.1);

  switch (id) {
    case "network": { // A physical graph. Bridges double as message paths.
      const nodes=[[-5,7,2],[4.8,6,2],[0,11,-3],[-4,16,-1],[5,15,1],[0,21,2]];
      for (const [a,b] of [[0,1],[0,2],[1,2],[0,3],[1,4],[2,3],[2,4],[3,5],[4,5],[2,5]]) {
        beam(edge,nodes[a],nodes[b],.49);
        beam(light,nodes[a].map((n,i)=>i===2?n+.47:n),nodes[b].map((n,i)=>i===2?n+.47:n),.075);
      }
      for(const i of [0,1,2]) beam(shell,[0,2,0],nodes[i],.96);
      nodes.forEach(p=>hub(p,2.05));
      for(const a of [-1,1]){
        beam(edge,[a*7,3,-2],[a*7,12,-2],.39);
        hub([a*7,12,-2],1.3);
      }
      break;
    }
    case "sessions": { // A time-limited enclosure, narrow at the countdown gate.
      disc(glass,[0,7,0],5.4,9,.75);
      disc(glass,[0,16,0],.75,9,5.4);
      for(const y of [2.7,20.3]){
        disc(shell,[0,y,0],6.1,1.3);
        ring(light,[0,y,0],6.15,.09);
      }
      for(let i=0;i<6;i++){
        const angle=i*PI/3;
        beam(edge,circle(5.6,3,angle),circle(5.6,20,angle),.18);
      }
      for(let i=0;i<7;i++) ring(i===3?light:shell,[0,11.5+(i-3)*2.35,0],1.35+Math.abs(i-3)*1.18,.17);
      for(let j=0;j<48;j++){
        const a=j*PI/24;
        block(j%4===0?light:edge,circle(6.68,20.35,a),j%4===0?1.18:.57,.22,.16,-a);
      }
      break;
    }
    case "evaluation":
    case "report": {
      // Offset report pages and a three-row inspection surface.
      for(let layer=0;layer<3;layer++) {
        block(layer===2?shell:edge,[layer-1,11+layer*.5,layer*1.7-1.7],12.7,19,1.35,0,.58);
      }
      block(glass,[1,12,2.45],11.6,17.7,.4,0,.26);
      for (let i=0;i<3;i++) {
        const y=17-i*4.9;
        block(edge,[2.3,y+.45,2.72],6.3,.57,.1);
        block(edge,[1.3,y-.5,2.72],4.3,.31,.1);
        ring(edge,[-2.6,y,2.8],1.26,.12,0);
      }
      beam(shell,[-8,6,1],[-8,19,1],.39);
      beam(shell,[-8,15,1],[-5,18,1],.39);
      for(const p of [[-8,6,1],[-8,19,1],[-5,18,1]])orb(light,p,.74);
      break;
    }
    case "trust": { // A shield wraps the protected lines. Trust has a vault dial.
      const shape=new THREE.Shape();
      shape.moveTo(0,1); shape.bezierCurveTo(-7,5,-7,10,-7,18);
      shape.lineTo(0,21); shape.lineTo(7,18); shape.bezierCurveTo(7,10,7,5,0,1);
      for(const [mat,k,z,d] of [[shell,1,-2.4,4.8],[glass,.84,2.7,.3]]){
        const g=new THREE.ExtrudeGeometry(shape,{depth:d,bevelThickness:.25,bevelSize:.25,bevelSegments:2});
        put(mat,g.scale(k,k,1),[0,11*(1-k),z]);
      }
      for(const r of [2,4]) ring(shell,[0,12,3.4],r,.44,0);
      hub([0,12,3.6]);
      break;
    }
    case "anchors":
    case "bricks":
      for(let i=0;i<5;i++) {
        const offset=i%2?1.15:-1.15;
        for(const x of [-3.25,3.25]){
          block(i%3===0?edge:shell,[x+offset,3+i*3.2,0],6.25,2.95,7,.08*offset,.38);
          block(glass,[x+offset,3+i*3.2,3.52],5.4,.79,.3);
          block(light,[x+offset-1.7,3+i*3.2,3.7],1.25,.11,.1);
        }
      }
      for (const x of [-8.3,8.3]) {
        block(edge,[x,11,-3.2],.72,21,1.22);
        block(light,[x,15,-2.52],.1,12,.08);
        block(shell,[x*.78,21,-3.2],4.4,.8,1.3);
      }
      break;
    case "flows":
    case "reasons":
    case "why": {
      const ends=id==="flows"?[-6,0,6]:[-5,5];
      for(const x of ends){
        const y=x===0?21:x<0?14:18;
        const line=[[0,2,0],[0,7,0],[x,11,0],[x,y,0]];
        for(let i=1;i<line.length;i++){
          beam(shell,line[i-1],line[i],1.12);
          beam(light,[...line[i-1].slice(0,2),1.1],[...line[i].slice(0,2),1.1],.12);
        }
        hub([x,y,0],2);
        route(line.map(([x,y])=>[x,y,1.22]));
      }
      if(id==="flows") {
        for(const side of [-1,1]) {
          const curve=new THREE.CatmullRomCurve3([[6,side<0?14:18,0],[10,12,-1],[10,5,-3],[5,2,-2]].map(([x,y,z])=>point([x*side,y,z])));
          put(edge,new THREE.TubeGeometry(curve,24,.61,8,false),[0,0,0]);
          put(light,new THREE.TubeGeometry(curve,24,.1,6,false),[0,0,.62]);
        }
      }
      hub([0,7,0]);
      break;
    }
    case "get":
      beam(shell,[0,7,0],[0,20,0],1.75);
      for(const x of [-6,6])beam(shell,[0,6,0],[x,12,0],1.6);
      ring(light,[0,4,0],6,.3);
      route([[0,20,1.8],[0,8,1.8],[0,4,1.8]]);
      break;
    case "zones":
    case "products":
      if(id==="zones"){
        for(let j=0;j<12;j++){
          const a=PI*j/6;
          beam(edge,circle(7.5,1.7,a),circle(4.4,18.6,a),.22);
        }
        disc(shell,[0,18.8,0],4.4,1.2,3);
        hub([0,20.1,0],1.46);
      }
      for(let i=0;i<4;i++){
        const r=7-i*.89, y=i*4.5+3;
        if(id==="zones"){
          disc(glass,[0,y,0],r,3.75);
          disc(shell,[0,y+1.5,0],r+.1,.65);
          ring(light,[0,y+1,0],r+.12,.07);
        }else{
          block(glass,[0,y,0],7,4.5,7);
          block(shell,[0,y,0],14,1.7,10,i*.23,.72);
        }
      }
      break;
  }
}

// Each moving part is relative to its own foundation, even during camera travel.
export function instruments(buildings, labs) {
  const frames=[];
  let spotlight;
  const ceramic=new THREE.MeshStandardMaterial({color:0xdedee2,metalness:.44,roughness:.27});
  const black=new THREE.MeshStandardMaterial({color:0x242428,metalness:.55,roughness:.22});
  const light=new THREE.MeshBasicMaterial({color:0xeeeeef});
  const green=new THREE.MeshBasicMaterial({color:0x86efac});
  const red=new THREE.MeshBasicMaterial({color:0xf87171});
  const dot=new THREE.SphereGeometry(.6,14,10);
  const ease=(t,a,b)=>THREE.MathUtils.smoothstep(t,a,b);
  function attach(id,x,y,z){
    const focused = () => spotlight?.place.id === id;
    const mount=new THREE.Group();
    buildings.get(id).add(mount);
    mount.position.set(x,y,z);
    function part(parent,geo,mat,x=0,y=0,z=0){
      const item=new THREE.Mesh(geo,mat);
      item.position.set(x,y,z);
      parent.add(item);
      return item;
    }
    const bar=(parent,w,h,d,mat,...pos)=>part(parent,new THREE.BoxGeometry(w,h,d),mat,...pos);
    const band=(r,tube,mat,height,arc=2*PI)=>{
      const ring=part(mount,new THREE.TorusGeometry(r,tube,6,56,arc),mat,0,height,0);
      ring.rotation.x=PI/2;
      return ring;
    };
    if(id==="bricks" || id==="anchors"){
      // Lock two modules into the stack, then lift for the next assembly.
      for(const side of [-1,1]){
        const module=part(mount,new RoundedBoxGeometry(6.25,2.95,7,2,.42),ceramic);
        bar(module,5.5,1,.14,black,0,0,3.51);
        const latch=bar(module,4.5,.23,.08,light,0,0,3.62);
        for(const dx of [-1.45,1.45])for(const dz of [-1.8,1.8])
          part(module,new THREE.CylinderGeometry(.89,1,.66,16),black,dx,1.7,dz);
        frames.push(time=>{
          const t=(time/9+.18)%1, lift=1+ease(t,.59,.83)-ease(t,.07,.38);
          const open=1+ease(t,.73,.98)-ease(t,0,.23);
          module.position.set(side*(3.25+5.3*open)-.6,19.05+lift*3.4,0);
          latch.material=focused() ? red : lift<.04 ? green : light;
        });
      }
    }
    if(id==="network"){
      // Each capsule carries a message along an allowed edge.
      const nodes=[[-5,7,2],[-4,16,-1],[0,21,2],[5,15,1],[4.8,6,2],[0,11,-3]].map(point);
      for(let i=0;i<3;i++){
        const capsule=part(mount,new THREE.CapsuleGeometry(.68,1.65,4,10),ceramic);
        const signal=bar(capsule,1.45,.44,1.45,green);
        const dir=new THREE.Vector3();
        frames.push(time=>{
          // The reviewer has no route to the tester. Its packet stops at the relay.
          const blocked = focused() && i === 0;
          signal.material = blocked ? red : green;
          const u=((blocked ? time-spotlight.elapsed : time)*.53+2*i)%nodes.length;
          const a=nodes[Math.floor(u)],b=nodes[(Math.floor(u)+1)%nodes.length];
          capsule.position.lerpVectors(a,b,ease(u%1,0,1));
          capsule.quaternion.setFromUnitVectors(UP,dir.subVectors(b,a).normalize());
        });
      }
      for(const side of [-1,1]){
        const relay=band(9.4,.14,light,12,PI*.7);
        const satellite=part(relay,dot,green,9.4);
        satellite.scale.setScalar(1.35);
        frames.push(time=>{relay.rotation.z=time*.37+side*PI/2; relay.position.y=12+side*3*Math.sin(time*.37)});
      }
    }
    if(id==="report" || id==="evaluation"){
      const reader=bar(mount,14,.54,.9,light,1,19,3.5);
      for(const x of [-6.1,6.1]) bar(reader,1.1,1.37,1.5,black,x);
      const marks=[17,12.1,7.2].map(h=>part(mount,dot,green,-2.6,h,3.05));
      frames.push(time=>{
        const t=focused() ? Math.min(.68,spotlight.elapsed/5) : (time/7+.3)%1;
        reader.position.y=19.55-15*(ease(t,0,.64)-ease(t,.78,1));
        marks.forEach(m=>{m.visible=m.position.y>reader.position.y});
        marks[2].material=!focused() && Math.floor(time/7+.3)%2===0 ? red : green;
      });
    }
    if(id==="sessions"){
      const clock=band(7.45,.17,light,20.33,PI*1.86);
      const timer=part(clock,dot,green,7.45);
      const cursor=band(6.8,.11,green,16);
      frames.push(time=>{
        const t=(time/12+.12)%1;
        clock.rotation.z=-t*2*PI;
        cursor.position.y=19-15*(ease(t,0,.92)-ease(t,.92,1));
        timer.material=cursor.material=focused() || t>.83 ? red : green;
      });
      for(let i=0;i<7;i++){
        const grain=part(mount,dot,light);
        grain.scale.setScalar(.52);
        frames.push(time=>{
          const d=(i/7+time*.23)%1;
          grain.position.set(Math.sin(i)*.45,19-15*d,1.45+Math.abs(.5-d)*8.5);
        });
      }
    }
    if(id==="zones"){
      for(let i=0;i<4;i++){
        const radius=8.4-i*.85;
        const sweep=band(radius,.18,i===3?red:i===0?green:light,3+i*4.5,PI*1.41);
        const gate=bar(sweep,.72,1.6,2.8,ceramic,radius,0,0);
        bar(gate,.82,.62,2.92,black);
        frames.push(time=>{sweep.rotation.z=i*1.25+time*.34*(i%2?-1:1)});
      }
    }
    if(id==="flows"){
      for(let i=0;i<3;i++){
        const x=(i-1)*6, top=[14,21,18][i];
        const path=new THREE.CatmullRomCurve3([[0,2,2],[0,7,2],[x,11,2],[x,top,2]].map(point));
        const packet=part(mount,new RoundedBoxGeometry(1.64,1.64,1.64,1,.25),green);
        const halo=part(mount,new THREE.TorusGeometry(2.6,.15,6,36),light,x,top,0);
        frames.push(time=>{
          const t=(time/6+i/3)%1;
          packet.material=focused() && i===2 ? light : green;
          path.getPoint(ease(t,0,.82),packet.position);
          packet.rotation.y=time;
          packet.scale.setScalar(1-ease(t,.84,.99));
          halo.scale.setScalar(1+.44*Math.sin(PI*ease(t,.66,1)));
          halo.rotation.y=.62*Math.sin(time*.66+i);
        });
      }
    }
  }
  for(const lab of labs) attach(lab.id,lab.x,11.5,lab.z-5.8);
  let time=0;
  return (dt,view)=>{spotlight=view;time+=dt;for(const update of frames)update(time)};
}

import * as THREE from "./vendor/three/three.module.min.js";

// A repeating shipping line on the tower's lower screen. Each indexed stop
// leaves the belt stationary while hands, packages and tools make contact.
export function createDispatch(canvas){
  const renderer=new THREE.WebGLRenderer({canvas,antialias:true,alpha:false});
  const scene=new THREE.Scene();
  scene.background=new THREE.Color(0x29292e);
  const camera=new THREE.OrthographicCamera(-5.2,5.2,2.58,-2.58,.1,60);
  camera.position.set(3,8,20);
  camera.lookAt(0,1.92,0);
  scene.add(new THREE.HemisphereLight(0xffffff,0xbdbdc6,1.7));
  const key=new THREE.DirectionalLight(0xffffff,2.4);
  key.position.set(-4,9,5);
  scene.add(key);
  const rim=new THREE.DirectionalLight(0xffffff,1.25);
  rim.position.set(4,4,-6);
  scene.add(rim);

  // Share geometry across moving and fixed parts, including the shelf stock.
  const batches=[];
  function batch(geometry,count){
    const parts=new THREE.InstancedMesh(geometry,new THREE.MeshStandardMaterial({roughness:.72}),count);
    parts.frustumCulled=false;
    parts.count=0;
    batches.push(parts);
    scene.add(parts);
    return parts;
  }
  const cubes=batch(new THREE.BoxGeometry(),1250);
  const balls=batch(new THREE.SphereGeometry(.5,14,10),240);
  const drums=batch(new THREE.CylinderGeometry(.5,.5,1,16),180);
  const form=new THREE.Object3D(),color=new THREE.Color();
  const up=new THREE.Vector3(0,1,0),direction=new THREE.Vector3();
  const ink=0x19191d, steel=0x707078, silver=0xbcbcc2, paper=0xf4f4f5, green=0x86efac;
  const smooth=THREE.MathUtils.smoothstep;
  function put(set,tint){
    form.updateMatrix();
    set.setMatrixAt(set.count,form.matrix);
    set.setColorAt(set.count++,color.setHex(tint));
  }
  function shape(set,x,y,z,w,h,d,tint,rx=0,rz=0){
    form.position.set(x,y,z);
    form.rotation.set(rx,0,rz);
    form.scale.set(w,h,d);
    put(set,tint);
  }
  const box=(...p)=>shape(cubes,...p), ball=(...p)=>shape(balls,...p);
  function rod(a,b,diameter,tint){
    direction.subVectors(b,a);
    form.position.lerpVectors(a,b,.5);
    form.scale.set(diameter,direction.length(),diameter);
    form.quaternion.setFromUnitVectors(up,direction.normalize());
    put(drums,tint);
  }
  const point=(...p)=>new THREE.Vector3(...p);
  function carton(x,y,z,w,h,tint,closed=1){
    const depth=w*.84;
    box(x,y+h/2,z,w,h,depth,tint);
    box(x,y+h,z,w-.04,.012,depth-.04,ink);
    // Side flaps rotate around the two box rims.
    const angle=(1-closed)*1.97;
    for(const s of [-1,1]){
      box(x+s*w*(.5-.25*Math.cos(angle)),y+h+.015+w*.25*Math.sin(angle),z,w/2,.027,depth,tint,0,-s*angle);
    }
    if(closed===1) box(x,y+h+.034,z,.12,.016,depth+.02,0x77777b);
    box(x-w*.19,y+h*.47,z+depth*.5,w*.35,h*.42,.02,paper);
    for(let i=0;i<4;i++) box(x+w*(-.32+i*.069),y+h*.48,z+depth*.5+.015,.027,.15,.012,ink);
  }
  function racks(x){
    for(const dx of [-1.58,1.58]) box(x+dx,2.5,-3.6,.12,5,.14,steel);
    for(let i=0;i<4;i++){
      const y=.12+1.26*i;
      box(x,y,-4,3.22,.14,1.1,0x333339);
      for(let j=0;j<3;j++){
        const h=.61+.31*Math.abs(Math.sin(i*9+j*12));
        box(x+j-1,y+h/2+.07,-4,.92,h,.85,0x515157+i*0x060606);
        box(x+j-1,y+h/2+.07,-3.56,.09,h,.025,0x37373c);
        box(x+j-1.3,y+.26,-3.55,.2,.16,.02,0xb3b3b7);
      }
    }
    box(x,4.52,-3,2.15,.09,.26,paper);
  }

  // A bent elbow follows the target hand position with fixed limb lengths.
  function arm(shoulder,hand,side,sleeve){
    const axis=hand.clone().sub(shoulder);
    const half=axis.length()/2;
    axis.normalize();
    const bend=point(side*.55,-1,-.3);
    bend.addScaledVector(axis,-bend.dot(axis)).normalize();
    const elbow=shoulder.clone().lerp(hand,.5).addScaledVector(bend,Math.sqrt(Math.max(0,.56**2-half**2)));
    rod(shoulder,elbow,.235,sleeve);
    ball(elbow.x,elbow.y,elbow.z,.235,.235,.235,sleeve);
    rod(elbow,hand,.19,0x48484e);
    ball(hand.x,hand.y,hand.z,.22,.23,.27,ink);
  }
  function worker(x,job,t){
    const reach=Math.sin(Math.PI*t), bend=reach*.13;
    const z=-.86+bend, face=[0xb6b6ba,0x88888e,0xd2d2d4,0xa3a3a7][job];
    const shirt=job%2?0x323237:0x49494f;
    for(const s of [-1,1]){
      const foot=x+s*.28;
      box(foot,.12,-.91,.32,.24,.59,ink);
      rod(point(foot,.2,-.94),point(x+s*.18,1.6,-.94),.33,0x343439);
    }
    ball(x,1.7,-.93,.88,.62,.59,ink);
    box(x,2.11-bend,z,.85,1.04,.5,shirt,bend);
    for(const s of [-1,1]){
      box(x+s*.225,2.16-bend,z+.26,.11,.9,.035,silver,bend);
    }
    box(x,2-bend,z+.255,.86,.105,.055,silver,bend);
    ball(x,2.59-bend,z,.91,.32,.53,shirt);
    shape(drums,x,2.81-bend,z,.29,.35,.29,face);
    const head=point(x,3.13-bend,z+.11);
    ball(x,head.y,head.z,.6,.72,.59,face);
    ball(x,head.y+.05,head.z-.12,.64,.72,.5,ink);
    if(job===1 || job===3) ball(x,head.y-.24,head.z-.37,.43,.49,.41,ink);
    for(const s of [-1,1]){
      ball(x+s*.3,head.y,head.z,.105,.17,.1,face);
      ball(x+s*.108,head.y-.032,head.z+.27,.048,.066,.045,ink);
    }
    ball(x,head.y-.12,head.z+.29,.085,.12,.08,face);
    const helmet=job===1?0x76767c:paper;
    ball(x,head.y+.23,head.z,.73,.47,.75,helmet);
    shape(drums,x,head.y+.145,head.z+.055,.82,.065,.89,helmet,.09);
    box(x,head.y+.35,head.z,.105,.23,.68,helmet,.07);

    const lower=smooth(t,.1,.57), retract=smooth(t,.58,1);
    if(job===0 && t<.59){
      // Lower a small product into the carton.
      const y=2.89-.91*lower;
      shape(drums,x,y,.12,.39,.55,.39,paper);
      shape(drums,x,y+.32,.12,.24,.1,.24,ink);
      shape(drums,x,y,.12,.4,.14,.4,steel);
    }
    for(const s of [-1,1]){
      let dx=s*.46,hy=2.08,hz=-.42;
      if(job===0){
        dx=s*(.26+.29*retract);hy=2.86-.61*lower+.16*retract;hz=.12-.67*retract;
      }else if(job===1){
        const angle=1.97*(1-lower);
        dx=s*(.52-.38*Math.cos(angle));hy=2.46+.38*Math.sin(angle);hz=-.02-.57*retract;
      }else if(job===2 && s===1){
        dx=.38-.52*reach;hy=2.8;hz=-.27+.39*reach;
        box(x+dx,hy+.1,hz,.23,.22,.36,ink);
        box(x+dx,hy-.02,hz+.13,.19,.045,.16,green);
        if(reach>.52) box(x+dx,2.42,hz+.13,.49,.013,.03,green);
      }else if(job===3){
        dx=s*.6+.84*lower;hy=2.08+.46*reach;hz=-.27*lower;
      }
      // Return both hands to rest while the next package moves into place.
      const grip=smooth(t,0,.1)*(1-retract);
      arm(point(x+s*.414,2.55-bend,z),point(x+dx*grip+s*.47*(1-grip),hy*grip+2.03*(1-grip),hz*grip-.55*(1-grip)),s,shirt);
    }
  }

  function truck(x,travel){
    for(const offset of [-1.65,1.35]){
      shape(drums,x+offset,.49,-.2,1,.44,1,ink,Math.PI/2);
      shape(drums,x+offset,.49,.04,.5,.08,.5,silver,Math.PI/2);
    }
    box(x,.89,-1.05,5,.4,1.94,ink);
    box(x+1.65,1.84,-1,1.52,1.7,2,paper);
    box(x+1.65,2.19,.01,1.27,.77,.04,0x323238);
    box(x+1.38,1.59,.02,.32,.07,.06,ink);
    box(x+2.47,1.33,-1,.17,.25,1.9,steel);
    box(x+.02,2.32,-1,1.56,2.43,2,silver);
    for(let i=0;i<6;i++) box(x-.64+i*.237,2.36,.025,.039,2.19,.055,steel);
    box(x-1.61,1.11,-1,1.68,.16,2,steel);
    box(x-1.61,3.48,-1,1.68,.1,2,silver);
    box(x-1.61,2.3,-1.9,1.68,2.4,.1,ink);
    for(let i=0;i<2;i++)for(let j=0;j<3;j++){
      if(i===0 && j===1) continue;
      carton(x-2+i*.81,1.2+j*.72,-.57,.77,.67,0xaaaaae);
    }
    // The previous shipment rolls into the shadow at the back of the bay.
    if(travel<1) carton(x-2,1.92,-.57-travel*1.55,.77,.67,0xaaaaae);
  }
  const spacing=3.3, repeat=5.4*spacing;
  function line(x,phase){
    for(let i=0;i<5;i++)racks(x+i*spacing);
    const travel=smooth(phase,.68,1), task=Math.min(1,phase/.68);
    const mid=x+1.5*spacing;
    for(const dx of [-5,-2,2,5]){
      box(mid+dx,.8,0,.23,1.6,1.27,0x39393d);
      box(mid+dx,.1,0,.42,.2,1.51,ink);
    }
    box(mid,1.44,0,12.3,.33,1.45,steel);
    for(let i=0;i<44;i++){
      const px=mid-6+i*.28;
      shape(drums,px,1.57,0,.255,1.48,.255,silver,Math.PI/2);
      ball(px,1.56,.75,.1,.1,.05,ink);
    }
    box(mid,1.358,.738,12.3,.045,.05,paper);
    // The truck's lift connects the rollers with the loading bay.
    box(x+11.64,1.69,-.2,1.24,.14,1.18,steel);
    if(travel>0) carton(x-1.15*(1-travel),1.7,0,1.04,.68,0xbebec1,0);
    for(let i=0;i<4;i++){
      const px=x+i*spacing;
      worker(px,i,task);
      if(i<3){
        // The flaps stay closed after the second station.
        carton(px+travel*spacing,1.7,0,1.04,.68,0xbebec1,i===0?0:i===1?smooth(task,.1,.57):1);
      }else{
        const lift=smooth(task,.1,.57);
        carton(px+lift*.84+1.945*travel,1.7+.46*Math.sin(Math.PI*task)+.22*travel,-.27*lift-.30*travel,1.04-.27*travel,.68-.01*travel,0xbebec1);
      }
      box(px,1.45,.752,.55,.17,.04,ink);
      box(px,1.45,.78,.28,.052,.03,task>.6?green:paper);
    }
    truck(x+4.45*spacing,travel);
    for(let j=0;j<2;j++){
      const px=x+1.55+j*6.6;
      box(px,.16,1.57,1.64,.27,1.3,0x606065);
      for(let k=0;k<2;k++) for(let i=0;i<2;i++){
        carton(px-.38+k*.76,.32+i*.59,1.54,.71,.54,0x97979e);
      }
    }
  }
  let previous=-1;
  return time=>{
    if(time>=previous && time-previous<1/30) return;
    previous=time;
    for(const set of batches) set.count=0;
    box(0,-.1,0,38,.18,14,0x39393d);
    for(let i=-3;i<=3;i++)box(i*2.6,0,0,.024,.02,14,steel);
    const offset=(time*.73+spacing)%repeat;
    const phase=(time/3.6+.23)%1;
    for(const origin of [-repeat-offset,-offset,repeat-offset]){
      if(origin<8 && origin>-24) line(origin,phase);
    }
    for(const set of batches){
      set.instanceMatrix.needsUpdate=true;
      set.instanceColor.needsUpdate=true;
    }
    renderer.render(scene,camera);
  };
}

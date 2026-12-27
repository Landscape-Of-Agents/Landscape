// A central interchange and eleven destinations on the same road network.
// Each landmark has its own group so its screens, facade and moving parts
// always enter and leave the view together. Scenery is batched by material.
import { PERIOD, ROAD_Z } from "./land.js?v=47";
import * as THREE from "./vendor/three/three.module.min.js";
import { CHAPTERS, FEATURES } from "./features.js?v=50";
import { landmark, instruments } from "./architecture.js?v=47";

const ROW = (index) => 21 - index * 40;          // the front of each row of buildings
const NEAR = [20, 42], FAR = [76, 98, 132, 154]; // building centres left and right of the avenue
export const PLAZA_Z = -64;
export const FRONT_Y = 0.25;                     // the pavement

// Shuffle districts and sides once per visit. Jitter stays within each lot
// so streets, sight lines and the spaces for the monitor cameras stay clear.
function shuffled(items) {
  const copy = [...items];
  for (let i = copy.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [copy[i], copy[j]] = [copy[j], copy[i]];
  }
  return copy;
}
// The central plaza is a departure board. Each destination occupies a
// different road junction, with room for a district between landmarks.
export const DISTRICTS = shuffled(CHAPTERS).map(({id,name},i)=>({id,name,z:ROW(1+i)-5}));
export const PORTS = DISTRICTS.flatMap(({id:district,z}) =>
  shuffled(FEATURES.filter(f=>f.chapter===district)).map(({id,name},i) => ({
    id, name, district, x: i ? 32 : -32, z,
  })));
const destinations = shuffled(FEATURES);
const junctions = [[1,0],[1,-1],[0,-1],[-1,-1],[-1,0],[0,1]];
function site(id, name, [col,row], district) {
  const roadX = col * PERIOD, roadZ = row * PERIOD + ROAD_Z;
  const x = roadX + (Math.random() < .5 ? -1 : 1) * (26 + 8 * Math.random());
  const z = roadZ - 15 - 7 * Math.random();
  return {id, name, x, z, roadX, roadZ, district, landmark: !district};
}
export const PLAN = [
  ...destinations.map(({id,name,chapter},i)=>site(id, name, junctions[i], chapter)),
  site("reasons","Why Us?",[-1,1]),
  site("why","How it works",[1,1]),
  site("products","Platform",[2,0]),
  site("trust","Trust",[-2,0]),
  site("get","Install",[0,2]),
];
const EDGE = 172, BACK = ROW(6) - 14;
/** Streets: the axis they run along, where they lie, and their width. */
export const ROADS = [
  ...[1, 2, 3, 4, 5, 6].map((row) => ({ axis: "x", at: ROW(row) + 15, width: 10 })), { axis: "x", at: 36, width: 11 },
  { axis: "z", at: 0, width: 12 }, ...[-169, -115, -59, 59, 115, 169].map((at) => ({ axis: "z", at, width: 9 })),
];

const hash = (x, z, salt = 0) => { const v = Math.sin(x * 12.9898 + z * 78.233 + salt * 37.719) * 43758.5453; return v - Math.floor(v); };

/** Collects geometries and turns them into one mesh. */
function batch() {
  const parts = [];
  return {
    add(geometry, x = 0, y = 0, z = 0) { geometry.translate(x, y, z); parts.push(geometry); },
    mesh(material) {
      if (!parts.length) return null;
      const vertices = parts.reduce((sum, part) => sum + part.attributes.position.count, 0);
      const position = new Float32Array(vertices * 3), normal = new Float32Array(vertices * 3), uv = new Float32Array(vertices * 2), index = [];
      let offset = 0;
      for (const part of parts) {
        position.set(part.attributes.position.array, offset * 3); normal.set(part.attributes.normal.array, offset * 3); uv.set(part.attributes.uv.array, offset * 2);
        if (part.index) for (const value of part.index.array) index.push(value + offset);
        else for (let i=0; i<part.attributes.position.count; i++) index.push(offset+i);
        offset += part.attributes.position.count;
      }
      const geometry = new THREE.BufferGeometry();
      geometry.setAttribute("position", new THREE.BufferAttribute(position, 3)); geometry.setAttribute("normal", new THREE.BufferAttribute(normal, 3)); geometry.setAttribute("uv", new THREE.BufferAttribute(uv, 2));
      geometry.setIndex(index);
      parts.length = 0;
      return new THREE.Mesh(geometry, material);
    },
  };
}
const box = (w, h, d) => new THREE.BoxGeometry(w, h, d);

// ------------------------------------------------------------------ façades: a tile of 16 × 16 windows
const CELLS = 16, CELL_W = 0.96, CELL_H = 1.34;
function windows() {
  const make = (paint) => {
    const node = document.createElement("canvas");
    node.width = node.height = 512;
    paint(node.getContext("2d"));
    const texture = new THREE.CanvasTexture(node);
    texture.wrapS = texture.wrapT = THREE.RepeatWrapping;
    texture.colorSpace = THREE.SRGBColorSpace;
    texture.anisotropy = 8;
    return texture;
  };
  const each = (paint) => { for (let x = 0; x < CELLS; x++) for (let y = 0; y < CELLS; y++) paint(x * 32 + 2, y * 32 + 5, hash(x, y, 1), hash(x, y, 2)); };
  return {
    map: make((g) => {
      g.fillStyle = "#161619"; g.fillRect(0, 0, 512, 512);
      each((x, y, lit, tint) => {
        g.fillStyle = tint > .4 ? "#242427" : "#323236";
        g.fillRect(x, y, 29, 19);
        g.fillStyle = "#46464a"; g.fillRect(x, y+21, 31, 1);
        g.fillStyle = "#070708"; g.fillRect(x, y+23, 32, 3);
      });
    }),
    lights: make((g) => {
      g.fillStyle = "#000"; g.fillRect(0, 0, 512, 512);
      each((x, y, lit, tint) => {
        if (lit > .35) return;
        const n = Math.round(48+206*tint*tint);
        g.fillStyle = "rgb("+n+","+n+","+n+")";
        g.fillRect(x, y, 28, 15);
        g.fillStyle = "#ffffff40"; g.fillRect(x, y, 28, 3);
        g.fillStyle = "#0008"; g.fillRect(x+14, y, 2, 15);
      });
    }),
  };
}
/** Give a wall whole windows: how many across and up, starting at a tile of its own. */
function glaze(geometry, across, up, seed) {
  const uv = geometry.attributes.uv, u0 = Math.floor(seed * CELLS), v0 = Math.floor(seed * 7919) % CELLS;
  for (let i = 0; i < uv.count; i++) uv.setXY(i, (u0 + uv.getX(i) * across) / CELLS, (v0 + uv.getY(i) * up) / CELLS);
  return geometry;
}
const cells = (length, cell) => Math.max(1, Math.round(length / cell));
function tower(w, h, d, seed) {
  const geometry = glaze(box(w, h, d), cells(w, CELL_W), cells(h, CELL_H), seed), uv = geometry.attributes.uv;
  for (let i = 8; i < 16; i++) uv.setXY(i, 0.005, 0.005); // the roof has no windows
  return geometry;
}
function drum(top, bottom, h, sides, seed) {
  const geometry = new THREE.CylinderGeometry(top, bottom, h, sides, 1, true);
  if (sides === 4) geometry.rotateY(Math.PI / 4);
  return glaze(geometry.toNonIndexed(), cells(Math.PI * 2 * bottom * (sides === 4 ? 0.9 : 1), CELL_W), cells(h, CELL_H), seed);
}

/** Build the city. Returns tick(dt) for its traffic. */
export function buildCity(scene, { compact, glow }) {
  const { map, lights } = windows();
  const facade = new THREE.MeshStandardMaterial({ map, emissiveMap: lights, emissive: 0xffffff, emissiveIntensity: 1.2, metalness: 0.64, roughness: 0.38 });
  const stone = new THREE.MeshStandardMaterial({ color: 0x18181b, metalness: 0.2, roughness: 0.75 });
  const metal = new THREE.MeshStandardMaterial({ color: 0x828286, metalness: 0.8, roughness: 0.35 });
  const walls = batch(), solid = batch(), steel = batch(), pavement = batch(), asphalt = batch(), paint = batch(), warm = batch(), beacons = batch(), leaves = batch();

  const trim = batch(), rail = batch();
  const shell=batch(),glass=batch(),edge=batch(),paths=[];
  const materials={shell,glass,edge,light:trim,dark:solid,paths};
  /** A roof's edge, and now and then a mast with a red light. */
  function roof(x, y, z, w, d, seed) {
    solid.add(box(w + 0.3, 0.5, d + 0.3), x, y + 0.25, z);
    // Penthouse, perimeter lighting and rooftop mechanical equipment.
    for (const side of [-1,1]) trim.add(box(w,.055,.065),x,y+.22,z+side*(d/2+.16));
    for (let i=0;i<3;i++) steel.add(box(w*.13,.44,d*.12),x+w*(i*.16-.04),y+.71,z+d*.26);
    if (seed > 0.45) solid.add(box(w * 0.3, 1.5, d * 0.35), x - w * 0.18, y + 1.2, z);
    if (seed > 0.7) { steel.add(new THREE.CylinderGeometry(0.07, 0.12, 5, 6), x + w * 0.2, y + 2.9, z); beacons.add(new THREE.SphereGeometry(0.2, 8, 6), x + w * 0.2, y + 5.5, z); }
  }
  // The glass wings wrap around each landmark, rising to the height of
  // its lower structure. Each district has a different cross-section.
  function wings(id,x,z,seed) {
    // Two service cores feed the shield's glass galleries from behind.
    if(id==="trust" || id==="report") {
      for(const side of [-1,1]){
        walls.add(tower(3,25,4.8,seed),x+side*4.85,13,z-3.2);
        for(let i=0;i<10;i++) {
          const height=10+i*2.4;
          const width=i<6 ? 4.2 : 4.2-(i-6)*.73;
          edge.add(box(width,.32,5.1),x+side*5,height,z-3.3);
          trim.add(box(.12,.09,4.9),x+side*(5+width/2),height,z-3.3);
        }
      }
    }
    const curved=["sessions","zones","network"].includes(id);
    const stepped=["bricks","report","products"].includes(id);
    for (const side of [-1,1]) {
      const levels=stepped ? (side<0?4:6) : 5;
      for(let i=0;i<levels;i++){
        const angle=i/(levels-1), y=1.55+i*2.8;
        const dx=curved ? 6.75+1.5*Math.sin(angle*3.4) : stepped ? 7.7-angle*1.4 : 7.6;
        const width=curved ? 2 : 2.6;
        const depth=curved ? 10-6*angle : stepped ? 10-i*1.1 : 11-i*1.3;
        const center=z-angle*(curved?2.8:3.65);
        const px=x+dx*side;
        walls.add(tower(width,2.75,depth,seed+i*.1),px,y,center);
        edge.add(box(width+.28,.27,depth+.32),px,y+1.28,center);
        trim.add(box(width+.3,.065,.095),px,y+1.11,center+depth/2+.18);
        if(i===levels-1 && !stepped){
          steel.add(new THREE.CylinderGeometry(.08,.21,3.4,6),px,y+2.8,center);
          beacons.add(new THREE.SphereGeometry(.13,8,5),px,y+4.53,center);
        }
      }
      if(!stepped) {
        const spine=new THREE.CatmullRomCurve3([[8.2,.4,-.8],[9,8,-1.3],[8.1,13,-4],[4.1,17,-5.7]].map(([dx,h,d])=>new THREE.Vector3(x+side*dx,h,z+d)));
        shell.add(new THREE.TubeGeometry(spine,16,.29,7,false));
      }
    }
  }
  // Each laboratory fills a double lot. Its stepped galleries support a pair
  // of glazed observation towers and a maintenance bridge to the main deck.
  function galleries(id,x,z,seed) {
    const height={bricks:13,network:17,zones:12,flows:14,sessions:18,report:15}[id];
    for(const side of [-1,1]) {
      const wing=x+side*12.2;
      const h=height+(side<0?1:-1);
      for(let i=0;i<3;i++){
        const r=5.75-.71*i;
        const cx=x+side*(11.7-i*.6);
        const y=1.9+i*3.1;
        walls.add(drum(r,r,3.02,32,seed+.1*i),cx,y,z+.25);
        edge.add(new THREE.CylinderGeometry(r+.35,r+.35,.28,40),cx,y+1.48,z+.25);
        trim.add(new THREE.TorusGeometry(r+.08,.072,5,40).rotateX(Math.PI/2),cx,y+1.25,z+.25);
      }
      walls.add(drum(2.65,3.6,h-6,24,seed),wing,3+h/2,z-2.8);
      for(const dy of [-2.75,-1.35,0]){
        steel.add(new THREE.CylinderGeometry(2.95,3.2,.3,32),wing,h+dy,z-2.8);
        trim.add(new THREE.TorusGeometry(3,.06,5,32).rotateX(Math.PI/2),wing,h+dy+.1,z-2.8);
      }
      glass.add(new THREE.SphereGeometry(2.55,24,12).scale(1,.58,1),wing,h,z-2.8);
      const curve=new THREE.CatmullRomCurve3([[6,11.6,-3],[9,h-1.5,-3],[12,h-1.5,-3],[15,7.5,-2],[16,.5,0]].map(([dx,y,dz])=>new THREE.Vector3(x+side*dx,y,z+dz)));
      shell.add(new THREE.TubeGeometry(curve,22,.46,8,false));
      // Lamps inset into the wing terrace, clear of the walkable entrance.
      for(let i=0;i<6;i++){
        const a=i*.42;
        steel.add(box(.27,5.8,.32),x+side*(11.8+5.7*Math.cos(a)),3.2,z+.25+5.7*Math.sin(a));
      }
    }
  }
  const buildings = new Map();
  const finishes = new Map([
    [walls,facade],[solid,stone],[steel,metal],[trim,glow(0xeeeeef)],
    [warm,glow(0x969699)],[beacons,glow(0xf87171)],
    [shell,new THREE.MeshStandardMaterial({color:0xc9c9cc,metalness:.4,roughness:.29,emissive:0x242426})],
    [edge,new THREE.MeshStandardMaterial({color:0x85858b,metalness:.5,roughness:.28,emissive:0x19191c})],
    [glass,new THREE.MeshStandardMaterial({color:0x121216,metalness:.78,roughness:.17})]
  ]);
  function flush(parent) {
    for(const [batch,material] of finishes) {
      const part=batch.mesh(material);
      if(part) parent.add(part);
    }
  }
  // ---- the product's buildings: a podium that carries the screen, and a tower set back above it
  for (const { x, z, id, district } of PLAN) {
    const seed = hash(x, z, 3), top = 10.9, middle = z - 5.8;
    solid.add(box(15, top, 10), x, FRONT_Y + top / 2, z - 5.2);
    steel.add(box(15.2, 0.16, 10.2), x, FRONT_Y + top, z - 5.2);
    for (const side of [-1, 1]) steel.add(box(0.22, top, 0.22), x + side * 7.1, FRONT_Y + top / 2, z - 0.15);
    warm.add(box(12.6, 1.05, 0.08), x, FRONT_Y + 0.62, z - 0.2);                              // the lit shop front
    for (let bar = -5; bar <= 5; bar++) solid.add(box(0.12, 1.1, 0.12), x + bar * 1.2, FRONT_Y + 0.6, z - 0.14);
    // A recessed entrance, a canopy, and sun fins on each glass facade.
    steel.add(box(14.6,.11,1.3),x,1.86,z+.37);
    trim.add(box(14.55,.055,.08),x,1.82,z+1.05);
    for (const side of [-1,1]) {
      for (let fin=0;fin<4;fin++) steel.add(box(.07,8.68,.27),x+side*(6.16+fin*.22),6.35,z-.07);
      walls.add(tower(.09,9.7,9.9,seed),x+side*7.52,5.5,z-5.2);
    }
    // Ceramic corner braces and a recessed light seam around the roof.
    for(const side of [-1,1]) {
      shell.add(box(.35,10.8,1.5),x+side*7.48,5.8,z-1.2);
      trim.add(box(.09,8,.09),x+side*7.15,6,z+.06);
    }
    edge.add(box(15.8,.44,11.1),x,11.3,z-5.25);
    trim.add(box(15.4,.08,10.75),x,11.05,z-5.25);
    if (district) galleries(id,x,middle,seed);
    wings(id,x,middle,seed);
    const group = new THREE.Group();
    group.name = id;
    buildings.set(id,group);
    scene.add(group);
    landmark(id,[x,11.5,middle],1,materials);
    flush(group);
  }
  // ---- low-rise city blocks around the departure plaza
  const skylineSeed = Math.random() * 100;
  for (let row = 0; row < 7; row++) for (const side of [-1, 1]) for (const column of [...NEAR, ...FAR]) {
    const x = side * column, z = ROW(row);
    // Leave the six inner lots clear for the departure pads.
    if (column<=42 && row>=1 && row<=3) continue;
    if (compact && column > 110) continue;
    const seed = hash(x, z, skylineSeed), w = 11 + hash(x, z, 6) * 4, d = 9 + hash(x, z, 7) * 3, h = 4 + hash(x, z, skylineSeed+1) * (row > 4 ? 15 : 9);
    const dz=z-.6-d/2;
    if(seed<.2 && row>4) {
      // High altitude observatories with an open equatorial gallery.
      const height=h*1.31, r=w*.51;
      walls.add(drum(2.65,r*.72,height,12,seed),x,height/2,dz);
      for(const level of [.66,.96]) {
        const y=level*height;
        edge.add(new THREE.CylinderGeometry(r,3.1,2,24),x,y,dz);
        walls.add(drum(r,r,2,32,seed),x,y+1.95,dz);
        trim.add(new THREE.TorusGeometry(r,.1,6,36).rotateX(Math.PI/2),x,y+2.98,dz);
        steel.add(new THREE.TorusGeometry(r+1.1,.2,6,36).rotateX(Math.PI/2),x,y+1.08,dz);
      }
      glass.add(new THREE.SphereGeometry(r*.82,24,12),x,height+1,dz);
      steel.add(new THREE.CylinderGeometry(.07,.63,10,8),x,height+7,dz);
      beacons.add(new THREE.SphereGeometry(.23,8,6),x,height+12,dz);
      continue;
    }
    if(seed<.52) {
      const r=w*.46;
      walls.add(drum(r*.65,r,h,16,seed),x,FRONT_Y+h/2,dz);
      for(const k of [.18,.56,.92]){
        steel.add(new THREE.CylinderGeometry(r*(1.05-.35*k),r*(1.05-.35*k),.54,16),x,h*k,dz);
        trim.add(new THREE.TorusGeometry(r*(1.05-.35*k),.042,4,24).rotateX(Math.PI/2),x,h*k+.26,dz);
      }
      solid.add(new THREE.CylinderGeometry(.17,r*.68,6,16),x,h+3,dz);
      continue;
    }
    walls.add(tower(w, h, d, seed), x, FRONT_Y + h / 2, dz);
    if(seed>.73){
      for(let k=3;k<h;k+=3.8) steel.add(box(w+1,.3,d+.7),x,k,dz);
      for(const edgeX of [-.33,.33]) {
        edge.add(box(.62,h+2,1),x+w*edgeX,h/2+1,z-.49);
        trim.add(box(.08,h*.79,.06),x+w*edgeX,h*.57,z+.05);
      }
    }
    for(const side of [-1,1]){
      steel.add(box(.46,h+1.6,d*.26),x+side*w*.5,h/2+.6,dz);
      trim.add(box(.056,h*.72,.07),x+side*(w*.5-.38),h*.62,z-.54);
    }
    if (h > 22) { walls.add(tower(w * 0.65, h * 0.3, d * 0.65, seed + 0.1), x, FRONT_Y + h * 1.15, z - 0.6 - d / 2); roof(x, FRONT_Y + h * 1.3, z - 0.6 - d / 2, w * 0.65, d * 0.65, seed); } else roof(x, FRONT_Y + h, z - 0.6 - d / 2, w, d, seed);
  }
  // ---- pavements, lamps, and trees; nothing stands in front of a screen
  const lamps = [];
  for (let row = 0; row < 7; row++) for (const side of [-1, 1]) for (const pair of [NEAR, FAR.slice(0, 2), FAR.slice(2)]) {
    const middle = (side * (pair[0] + pair[1])) / 2, z = ROW(row);
    pavement.add(box(43, FRONT_Y, 20), middle, FRONT_Y / 2, z - 4.5);
    for (const [offset, tree] of [[-20.2, false], [-1.6, false], [1.6, true], [20.2, true]]) {
      const x = middle + offset;
      if (Math.abs(offset)<2 && row>=1 && row<=3 && pair===NEAR) continue;
      if (tree) { solid.add(new THREE.CylinderGeometry(0.12, 0.17, 1.8, 6), x, 1.1, z + 3.6); leaves.add(new THREE.IcosahedronGeometry(1.15 + hash(x, z) * 0.35, 1), x, 2.9, z + 3.6); }
      else { steel.add(new THREE.CylinderGeometry(0.07, 0.1, 4.6, 6), x, 2.5, z + 4.2); steel.add(box(0.1, 0.1, 1.3), x, 4.8, z + 4.8); lamps.push([x, 4.7, z + 5.4]); }
    }
  }
  // Satellite districts share the materials of downtown. Offices step down
  // towards each site, leaving a clear approach to the front screen.
  function grove(x,z,size) {
    solid.add(new THREE.CylinderGeometry(.12,.24,size*.55,5),x,size*.275,z);
    for(let i=0;i<3;i++){
      leaves.add(new THREE.ConeGeometry(size*(.27-i*.048),size*.53,7),
        x,size*(.49+i*.18),z);
    }
  }
  for(const {x,z,roadX,roadZ} of PLAN) {
    const side = Math.sign(x-roadX);
    pavement.add(box(43, FRONT_Y, 28), x, FRONT_Y/2, z-4);
    // A lit walkway meets the main road.
    const depth = roadZ-z-3;
    solid.add(box(7,.18,depth),x,.09,z+depth/2);
    for(const dir of [-1,1]){
      trim.add(box(.09,.05,depth),x+dir*3.4,.26,z+depth/2);
      for(let i=0;i<4;i++){
        const bx=x+dir*(11+2.7*i), bz=z+6;
        steel.add(new THREE.CylinderGeometry(.09,.2,1.5,6),bx,.97,bz);
        warm.add(new THREE.CylinderGeometry(.17,.17,.28,6),bx,1.8,bz);
        lamps.push([bx,1.94,bz]);
      }
    }
    for(const dx of [-46,-28,-12,12,28,46]) for(const dz of [-46,-30,-14,14,30,46]) {
      const bx=roadX+dx, bz=roadZ+dz, seed=hash(bx,bz,skylineSeed);
      if(Math.hypot(dx,dz)>55 || (dx*side>0 && (dz<0 && dz>-40 || Math.abs(bx-x)<12))) continue;
      if(seed < .47 || dz>0 && dx*side>0) {
        for(let j=0;j<5;j++) grove(bx+10*hash(bx,bz,j)-5,bz+10*hash(bz,bx,j)-5,2.5+hash(bx+j,bz)*4);
        continue;
      }
      const h=3+seed*seed*10, d=7+hash(bz,bx)*4, w=8+hash(bx,bz)*4;
      pavement.add(box(14,.24,14),bx,.12,bz);
      walls.add(tower(w,h,d,seed),bx,h/2+.24,bz);
      roof(bx,h+.24,bz,w,d,seed*.7);
      for(const edge of [-1,1]) steel.add(box(.28,h,.32),bx+edge*w*.45,h/2,bz+d/2);
      warm.add(box(w*.74,.11,.07),bx,1.5,bz+d/2+.04);
    }
  }
  // Six landing pads link the plaza to the outlying workflows.
  for (const {x,z} of PORTS) {
    const side=Math.sign(x);
    for (const [r,h,y] of [[12,1.15,.78],[10.5,.68,1.63],[8,.5,2.2]]) {
      steel.add(new THREE.CylinderGeometry(r,r+.55,h,48),x,y,z);
      trim.add(new THREE.TorusGeometry(r,.09,6,56).rotateX(Math.PI/2),x,y+h/2,z);
    }
    for (let i=0;i<14;i++){
      const a=2*Math.PI*i/14;
      solid.add(box(1.1,.55,2.3).rotateY(a),x+Math.sin(a)*9.4,2.1,z+Math.cos(a)*9.4);
    }
    const lane = new THREE.CatmullRomCurve3([[x,2.45,z],[side*18,2.7,z],[side*12,5,z+(PLAZA_Z-z)*.45],[side*10.8,9.7,PLAZA_Z]].map(p=>new THREE.Vector3(...p)));
    steel.add(new THREE.TubeGeometry(lane,32,.55,8,false));
    trim.add(new THREE.TubeGeometry(lane,32,.085,6,false),0,.52,0);
    for(let i=0;i<9;i++) grove(x+side*(14+5*hash(x,z,i)),z-10+2.4*i,3+hash(z,x,i)*5);
  }
  // ---- roads: the surface, dashes between crossings, and crosswalks at the avenue
  for (const road of ROADS) {
    const long = road.axis === "x" ? EDGE * 2 : 36 - BACK, centre = road.axis === "x" ? 0 : (36 + BACK) / 2;
    const plane = new THREE.PlaneGeometry(...(road.axis === "x" ? [long, road.width] : [road.width, long])).rotateX(-Math.PI / 2);
    asphalt.add(plane, road.axis === "x" ? 0 : road.at, road.axis === "x" ? 0.03 : 0.035, road.axis === "x" ? road.at : centre);
    const crossings = ROADS.filter((other) => other.axis !== road.axis);
    for (let along = centre - long / 2 + 2; along < centre + long / 2; along += 5) {
      if (crossings.some((other) => Math.abs(other.at - along) < other.width / 2 + 3)) continue;
      paint.add(box(...(road.axis === "x" ? [2.2, 0.02, 0.16] : [0.16, 0.02, 2.2])), road.axis === "x" ? along : road.at, 0.06, road.axis === "x" ? road.at : along);
    }
    if (road.axis === "x") for (const side of [-1, 1]) for (let stripe = -4; stripe <= 4; stripe++) paint.add(box(2.4, 0.02, 0.5), side * 8.2, 0.06, road.at + stripe * 1.05);
  }
  // Elevated twin-track transit follows the avenue and crosses the four districts.
  // The platforms leave the street clear in front of every demo.
  const length = 278;
  for(const side of [-1,1]) {
    const x=side*4.7;
    rail.add(box(2.8,.48,length),x,6.7,-97);
    for (const shift of [-1.32,1.32]) trim.add(box(.085,.085,length),x+shift,6.98,-97);
    for (let z=21;z>-234;z-=20) {
      solid.add(new THREE.CylinderGeometry(.43,.62,6.6,8),x,3.3,z);
      steel.add(box(2.62,.45,1),x,6.36,z);
    }
    for (const z of [-17,-97,-177]) {
      rail.add(box(2.8,.35,17),x+side*2.8,6.9,z);
      for(let j=-6;j<=6;j+=4)steel.add(box(.16,2.3,.16),x+side*3.75,8.15,z+j);
      rail.add(box(3.2,.15,16),x+side*2.6,9.36,z);
      trim.add(box(.15,.1,16),x+side*1.05,9.22,z);
    }
  }
  // Bowstring footbridges join opposite districts above the trains.
  for(const z of [-34,-114,-194]){
    rail.add(box(26,.56,4),0,11.2,z);
    for(const side of [-1,1]){
      const edge=z+side*1.95;
      trim.add(box(26,.14,.1),0,11.46,edge);
      const arc=new THREE.CatmullRomCurve3(Array.from({length:13},(_,i)=>{
        const x=(i-6)*2;
        const y=11.5+7*(1-x*x/144);
        if(i%2 && i<12) steel.add(box(.065,y-11.5,.065),x,(y+11.5)/2,edge);
        return new THREE.Vector3(x,y,edge);
      }));
      steel.add(new THREE.TubeGeometry(arc,24,.18,6,false));
      trim.add(new THREE.TubeGeometry(arc,24,.064,5,false),0,.17,0);
      steel.add(new THREE.CylinderGeometry(.8,1,11.1,12),side*11.5,5.55,z);
      walls.add(tower(3,12.4,3.4,.2),side*13,6.2,z);
    }
  }
  // A lit, circular concourse under the crane at the interchange.
  solid.add(new THREE.CylinderGeometry(9.4,9.6,.54,64),0,.41,PLAZA_Z);
  for (const radius of [7.1,8.7,9.25]) trim.add(new THREE.TorusGeometry(radius,.065,6,80).rotateX(Math.PI/2),0,.74,PLAZA_Z);
  for (let n=0;n<32;n++){
    const angle=n*Math.PI/16;
    steel.add(box(.48,.14,1.05).rotateY(angle),Math.sin(angle)*7.88,.71,PLAZA_Z+Math.cos(angle)*7.88);
  }
  // Circular interchange around the crane, with guide lights on the rim.
  for(const radius of [10.2,11.4]){
    edge.add(new THREE.TorusGeometry(radius,.28,6,96).rotateX(Math.PI/2),0,9.6,PLAZA_Z);
    trim.add(new THREE.TorusGeometry(radius,.055,5,96).rotateX(Math.PI/2),0,9.9,PLAZA_Z);
  }
  for(let i=0;i<48;i++){
    const a=i*Math.PI/24;
    steel.add(box(.25,.35,1.2).rotateY(a),10.8*Math.sin(a),9.6,PLAZA_Z+10.8*Math.cos(a));
  }
  for(const side of [-1,1]) {
    for(const offset of [-.46,.46]) {
      const x=side*10.8*Math.cos(offset);
      steel.add(new THREE.CylinderGeometry(.28,.6,9.5,12),x,4.75,PLAZA_Z+10.8*Math.sin(offset));
    }
  }
  for(const {at} of ROADS.filter(r=>r.axis==="x")){
    for(const edge of [-1,1]){
      for(const x of [-144,-87,-31,31,87,144]){
        paint.add(box(43,.02,.09),x,.064,at+edge*4.46);
      }
    }
  }
  const lit = (color, k) => { const material = glow(color); material.color.multiplyScalar(k); return material; };
  flush(scene);
  scene.add(rail.mesh(stone),
    pavement.mesh(new THREE.MeshStandardMaterial({color:0x202023,roughness:.9})),
    asphalt.mesh(new THREE.MeshStandardMaterial({color:0x080809,roughness:.85,polygonOffset:true,polygonOffsetFactor:-1})),
    paint.mesh(lit(0xffffff,.45)),
    leaves.mesh(new THREE.MeshStandardMaterial({color:0x343438,roughness:.95,flatShading:true})));
  // Lamp light: a soft point at each head, and a pool on the ground
  const halo = document.createElement("canvas");
  halo.width = halo.height = 64;
  { const g = halo.getContext("2d"), fade = g.createRadialGradient(32, 32, 1, 32, 32, 32); fade.addColorStop(0, "rgba(255,255,255,1)"); fade.addColorStop(0.25, "rgba(240,240,245,.35)"); fade.addColorStop(1, "rgba(225,225,230,0)"); g.fillStyle = fade; g.fillRect(0, 0, 64, 64); }
  const soft = new THREE.CanvasTexture(halo);
  soft.colorSpace = THREE.SRGBColorSpace;
  const heads = new THREE.BufferGeometry();
  heads.setAttribute("position", new THREE.Float32BufferAttribute(lamps.flat(), 3));
  scene.add(new THREE.Points(heads, new THREE.PointsMaterial({ map: soft, size: 3, transparent: true, depthWrite: false, blending: THREE.AdditiveBlending })));
  const pools = new THREE.InstancedMesh(new THREE.PlaneGeometry(11, 11).rotateX(-Math.PI / 2), new THREE.MeshBasicMaterial({ map: soft, transparent: true, opacity: 0.34, depthWrite: false, blending: THREE.AdditiveBlending }), lamps.length);
  const pose = new THREE.Object3D();
  lamps.forEach(([x, , z], index) => { pose.position.set(x, 0.3, z); pose.updateMatrix(); pools.setMatrixAt(index, pose.matrix); });
  scene.add(pools);

  // Soft contact shadows ground the office towers on their blocks.
  const shadows=new THREE.InstancedMesh(new THREE.PlaneGeometry(32,27).rotateX(-Math.PI/2),
    new THREE.MeshBasicMaterial({ map:soft,color:0x000000,opacity:.92,transparent:true,depthWrite:false }),84);
  let shadowIndex=0;
  for(let row=0;row<7;row++) for(const side of [-1,1]) for(const column of [...NEAR,...FAR]){
    pose.position.set(side*column+1.5,FRONT_Y+.012,ROW(row)-6); pose.updateMatrix();
    shadows.setMatrixAt(shadowIndex++,pose.matrix);
  }
  scene.add(shadows);

  // ---- traffic: cars keep to their lane and drive on forever
  const trains = [-1,1].map(side=>{
    const train=new THREE.Group();
    const carriage=new THREE.MeshStandardMaterial({color:0x97979d,metalness:.65,roughness:.4});
    for(let i=-1;i<=1;i++){
      const car=new THREE.Mesh(box(2,1.45,7.2),carriage);
      car.position.set(0,7.75,7.6*i);
      const light=new THREE.Mesh(box(2.025,.47,6.6),glow(0xf1f1f3));
      light.position.set(0,7.9,7.6*i);
      train.add(car,light);
    }
    train.position.x=side*4.7;
    scene.add(train);
    return train;
  });
  let travel=0;
  const count = compact ? 22 : 46;
  const body = new THREE.InstancedMesh(box(2.7, 0.62, 1.2).translate(0, 0.55, 0), new THREE.MeshStandardMaterial({ color: 0x9a9ca8, metalness: 0.7, roughness: 0.3 }), count);
  const cabin = new THREE.InstancedMesh(box(1.4, 0.5, 1.05).translate(-0.15, 1.05, 0), new THREE.MeshStandardMaterial({ color: 0x0c0d11, metalness: 0.4, roughness: 0.15 }), count);
  const front = new THREE.InstancedMesh(box(0.08, 0.2, 1).translate(1.36, 0.6, 0), glow(0xf2f2f3), count), rear = new THREE.InstancedMesh(box(0.08, 0.16, 1).translate(-1.36, 0.62, 0), glow(0xe5484d), count);
  const cars = Array.from({ length: count }, (_, index) => { const road = ROADS[index % ROADS.length], side = index % 2 ? 1 : -1; return { road, side, speed: 4 + hash(index, 1) * 3, along: hash(index, 2) }; });
  for (const part of [body, cabin, front, rear]) { part.frustumCulled = false; scene.add(part); }
  const animateLabs=instruments(buildings,PLAN.filter(p=>!p.landmark));
  const pulses=new THREE.InstancedMesh(new THREE.SphereGeometry(1,10,8),glow(0x96efbc),paths.length);
  pulses.frustumCulled=false;
  scene.add(pulses);
  let phase=0;
  function tick(dt, spotlight) {
    animateLabs(dt, spotlight);
    phase=(phase+dt*.19)%1;
    paths.forEach(({curve,scale,id},i)=>{
      curve.getPoint((phase+i*.37)%1,pose.position);
      pose.scale.setScalar(buildings.get(id).visible ? .44*scale : 0);
      pose.updateMatrix();
      pulses.setMatrixAt(i,pose.matrix);
    });
    pose.scale.setScalar(1);
    pulses.instanceMatrix.needsUpdate=true;
    travel=(travel+dt*14)%254;
    trains[0].position.z=30-travel;
    trains[1].position.z=-224+(travel+90)%254;
    cars.forEach((car, index) => {
      const { axis, at, width } = car.road, long = axis === "x" ? EDGE * 2 : 36 - BACK;
      car.along = (car.along + (dt * car.speed) / long) % 1;
      const run = car.side > 0 ? car.along : 1 - car.along;
      if (axis === "x") { pose.position.set(-EDGE + run * long, 0, at + car.side * width * 0.25); pose.rotation.y = car.side > 0 ? 0 : Math.PI; }
      else { pose.position.set(at - car.side * width * 0.25, 0, BACK + run * long); pose.rotation.y = car.side > 0 ? -Math.PI / 2 : Math.PI / 2; }
      pose.updateMatrix();
      for (const part of [body, cabin, front, rear]) part.setMatrixAt(index, pose.matrix);
    });
    for (const part of [body, cabin, front, rear]) part.instanceMatrix.needsUpdate = true;
  }
  tick(0);
  return { tick, buildings };
}

/** The city as a small map: an SVG drawn from the same plan. Its buildings carry data-go. */
export function cityMap() {
  const points = PLAN.filter(p=>p.district).map(p=>p.x+","+(p.z-5)).join(" ");
  return `<svg viewBox="-820 -465 1640 1280" aria-hidden="true">
    ${[-2,-1,0,1,2].map(i=>`<path d="M${i*PERIOD} -420V750 M-760 ${i*PERIOD+ROAD_Z}H760" stroke-width="22"/>`).join("")}
    <path d="M0 ${PLAZA_Z} L${points} Z" stroke-width="12" style="stroke:#78787e"/>
    ${PLAN.map(({id,name,x,z,district})=>`<circle data-go="${id}" cx="${x}" cy="${z-5}" r="${district?76:57}"><title>${name}</title></circle>`).join("")}
    <circle data-go="home" cx="0" cy="${PLAZA_Z}" r="65"><title>Overview</title></circle>
    <circle class="here" r="44" style="stroke-width:12"/></svg>`;
}

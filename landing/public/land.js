// The land: ground without an edge. One terrain mesh follows the camera and takes its height from the
// world position, so it goes on in every direction. Under the city it is flat; past that rise ridges
// drawn with contour lines, cut by lit roads that repeat forever. Along the roads stand the suburbs:
// towers placed by a hash of their cell and moved along with the camera.
//
// The height function exists twice, here in JavaScript and in the shader: change both together.

import * as THREE from "./vendor/three/three.module.min.js";

export const PERIOD = 320;                 // the road network repeats every PERIOD units
export const ROAD_Z = 36;
const ROAD_X = 0;      // one road runs north-south, one east-west in front of the product
export const HORIZON = 0x17171a;    // the colour the land and the sky meet in
const smooth = (a, b, v) => { const t = Math.min(1, Math.max(0, (v - a) / (b - a))); return t * t * (3 - 2 * t); };
const wrap = (v) => Math.abs(((((v + PERIOD / 2) % PERIOD) + PERIOD) % PERIOD) - PERIOD / 2);

/** Distance from the city: zero on the flat ground it stands on. */
function coreDistance(x, z) { return Math.hypot(x - Math.min(80, Math.max(-80, x)), z - Math.min(12, Math.max(-190, z))); }
/** Distance to the nearest road. */
const roadDistance = (x, z) => Math.min(wrap(x - ROAD_X), wrap(z - ROAD_Z));
/** The height of the ground at a point. */
export function height(x, z) {
  const junction = Math.hypot(wrap(x - ROAD_X), wrap(z - ROAD_Z));
  const mask = smooth(104, 178, coreDistance(x, z)) * smooth(7, 56, roadDistance(x, z)) * smooth(62, 100, junction);
  if (mask <= 0) return 0;
  const qx = x + 18 * Math.sin(z * 0.021) + 9 * Math.sin(z * 0.047 + 1.3), qz = z + 16 * Math.sin(x * 0.019 + 2) + 8 * Math.sin(x * 0.053);
  const r1 = 1 - Math.abs(Math.sin(qx * 0.0231 + qz * 0.0117)), r2 = 1 - Math.abs(Math.sin(qx * -0.0153 + qz * 0.0274 + 1.7));
  const r3 = 1 - Math.abs(Math.sin(qx * 0.061 + qz * 0.043)), r4 = 1 - Math.abs(Math.sin(qx * -0.087 + qz * 0.113));
  return mask * (13 * r1 + 36 * r1 * r1 * r2 + 10 * r3 * r2 + 3 * r4 * r3);
}
const HEIGHT_GLSL = `
  float wrapRoad(float v) { return abs(mod(v + ${PERIOD / 2}.0, ${PERIOD}.0) - ${PERIOD / 2}.0); }
  float roadDistance(vec2 p) { return min(wrapRoad(p.x - ${ROAD_X}.0), wrapRoad(p.y - ${ROAD_Z}.0)); }
  float coreDistance(vec2 p) { return length(vec2(p.x - clamp(p.x, -80.0, 80.0), p.y - clamp(p.y, -190.0, 12.0))); }
  float landHeight(vec2 p) {
    float junction = length(vec2(wrapRoad(p.x - ${ROAD_X}.0), wrapRoad(p.y - ${ROAD_Z}.0)));
    float mask = smoothstep(104.0, 178.0, coreDistance(p)) * smoothstep(7.0, 56.0, roadDistance(p)) * smoothstep(62.0, 100.0, junction);
    vec2 q = vec2(p.x + 18.0 * sin(p.y * 0.021) + 9.0 * sin(p.y * 0.047 + 1.3), p.y + 16.0 * sin(p.x * 0.019 + 2.0) + 8.0 * sin(p.x * 0.053));
    float r1 = 1.0 - abs(sin(q.x * 0.0231 + q.y * 0.0117)), r2 = 1.0 - abs(sin(q.x * -0.0153 + q.y * 0.0274 + 1.7));
    float r3 = 1.0 - abs(sin(q.x * 0.061 + q.y * 0.043)), r4 = 1.0 - abs(sin(q.x * -0.087 + q.y * 0.113));
    return mask * (13.0 * r1 + 36.0 * r1 * r1 * r2 + 10.0 * r3 * r2 + 3.0 * r4 * r3);
  }`;

/** Build the land and sky. update(focus, eye, time) keeps them around the camera. */
export function createLand(scene, { compact }) {
  const horizon = new THREE.Color(HORIZON);
  const size = compact ? 760 : 1000, cells = compact ? 128 : 192, step = size / cells;

  // ---- the ground
  const geometry = new THREE.PlaneGeometry(size, size, cells, cells);
  geometry.rotateX(-Math.PI / 2);
  const ground = new THREE.Mesh(geometry, new THREE.ShaderMaterial({
    uniforms: { uTime: { value: 0 }, uHorizon: { value: horizon }, uFar: { value: size / 2 } },
    vertexShader: `varying vec3 vW; ${HEIGHT_GLSL}
      void main() { vec4 w = modelMatrix * vec4(position, 1.0); w.y = landHeight(w.xz); vW = w.xyz; gl_Position = projectionMatrix * viewMatrix * w; }`,
    fragmentShader: `
      varying vec3 vW; uniform float uTime, uFar; uniform vec3 uHorizon; ${HEIGHT_GLSL}
      float grid(vec2 p, float s) { vec2 q = p / s, g = abs(fract(q - 0.5) - 0.5) / fwidth(q); return 1.0 - min(min(g.x, g.y), 1.0); }
      float contour(float h, float s) { float q = h / s; return 1.0 - min(abs(fract(q - 0.5) - 0.5) / max(fwidth(q), 1e-4), 1.0); }
      // A road along one axis: its surface, its dashes, and the lights that travel on it
      vec3 road(float across, float along, float lane, float px) {
        float d = abs(across);
        float surface = 1.0 - smoothstep(2.6, 2.6 + px, d);
        float edge = 1.0 - smoothstep(0.05, 0.05 + px * 1.5, abs(d - 2.6));
        float dash = (1.0 - smoothstep(0.06, 0.06 + px * 1.5, d)) * step(0.5, fract(along / 5.0));
        float side = across > 0.0 ? 1.0 : -1.0;
        float cell = fract((along * side + uTime * 5.0 + lane) / 46.0 * 1.0);
        float light = (1.0 - smoothstep(0.1, 0.42, abs(d - 1.3))) * smoothstep(0.90, 0.995, cell);
        return vec3(surface, edge * 0.32 + dash * 0.4, light * 0.8);
      }
      void main() {
        vec3 n = normalize(cross(dFdx(vW), dFdy(vW))); if (n.y < 0.0) n = -n;
        float away = length(vW.xz - cameraPosition.xz);
        float light = max(dot(n, normalize(vec3(0.45, 0.62, 0.5))), 0.0);
        vec3 color = vec3(0.006, 0.006, 0.007) + vec3(0.05, 0.05, 0.054) * light * smoothstep(0.0, 9.0, vW.y);
        float near = smoothstep(210.0, 20.0, away);
        float flat_ = 1.0 - smoothstep(0.2, 2.5, vW.y);
        color += vec3(0.022) * grid(vW.xz, 6.0) * near * flat_ + vec3(0.03) * grid(vW.xz, 42.0) * flat_;
        // Contour lines: the land drawn like a map
        color += vec3(0.62, 0.64, 0.74) * contour(vW.y, 2.4) * 0.12 * smoothstep(0.4, 3.0, vW.y);
        color += vec3(0.62, 0.64, 0.74) * contour(vW.y, 12.0) * 0.42 * smoothstep(0.4, 3.0, vW.y);
        // The two road families; the one north begins behind the features' area
        float ax = mod(vW.x - ${ROAD_X}.0 + ${PERIOD / 2}.0, ${PERIOD}.0) - ${PERIOD / 2}.0, az = mod(vW.z - ${ROAD_Z}.0 + ${PERIOD / 2}.0, ${PERIOD}.0) - ${PERIOD / 2}.0;
        vec3 ns = road(ax, vW.z, 0.0, fwidth(vW.x)) * (1.0 - step(abs(vW.x), 100.0) * step(-26.0, vW.z) * step(vW.z, ${ROAD_Z}.0));
        vec3 ew = road(az, vW.x, 17.0, fwidth(vW.z));
        float surface = max(ns.x, ew.x);
        color = mix(color, vec3(0.017), surface * 0.8) + vec3(0.8) * max(ns.y, ew.y) * mix(0.35, 1.0, near) + vec3(1.0, 0.98, 0.94) * max(ns.z, ew.z);
        float fog = 1.0 - exp(-pow(away * 0.0039, 2.0));
        fog = max(fog, smoothstep(uFar * 0.72, uFar * 0.97, away));
        gl_FragColor = vec4(mix(color, uHorizon, fog), 1.0);
        #include <tonemapping_fragment>
        #include <colorspace_fragment>
      }`,
  }));
  ground.frustumCulled = false;
  scene.add(ground);

  // ---- the sky: a glow along the horizon that fades to night, and stars
  const sky = new THREE.Mesh(new THREE.SphereGeometry(800, 32, 20), new THREE.ShaderMaterial({
    side: THREE.BackSide, depthWrite: false, uniforms: { uHorizon: { value: horizon } },
    vertexShader: "varying vec3 vD; void main(){ vD = position; gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.0); }",
    fragmentShader: `varying vec3 vD; uniform vec3 uHorizon;
      void main() {
        float h = max(normalize(vD).y, 0.0);
        vec3 color = mix(uHorizon, vec3(0.0016, 0.0016, 0.0022), 1.0 - exp(-h * 7.0));
        gl_FragColor = vec4(color, 1.0);
        #include <tonemapping_fragment>
        #include <colorspace_fragment>
      }`,
  }));
  sky.renderOrder = -2;
  sky.frustumCulled = false;
  scene.add(sky);
  const count = compact ? 800 : 1800, positions = new Float32Array(count * 3);
  for (let i = 0; i < count; i++) {
    const turn = Math.random() * Math.PI * 2, y = Math.pow(Math.random(), 1.4) * 0.92 + 0.04, flat = Math.sqrt(1 - y * y);
    positions.set([Math.cos(turn) * flat * 700, y * 700, Math.sin(turn) * flat * 700], i * 3);
  }
  const starGeometry = new THREE.BufferGeometry();
  starGeometry.setAttribute("position", new THREE.BufferAttribute(positions, 3));
  const stars = new THREE.Points(starGeometry, new THREE.PointsMaterial({ color: 0xffffff, size: 1.7, sizeAttenuation: false, transparent: true, opacity: 0.6, depthWrite: false, fog: false }));
  stars.renderOrder = -1;
  stars.frustumCulled = false;
  scene.add(stars);

  // ---- the suburbs: towers with lit windows
  const face = document.createElement("canvas");
  face.width = 128; face.height = 256;
  const g = face.getContext("2d");
  g.fillStyle = "#000"; g.fillRect(0, 0, 128, 256);
  for (let row = 0; row < 16; row++) for (let column = 0; column < 7; column++) {
    const lit = Math.sin(row * 12.9 + column * 78.2) * 43758.5; if (lit - Math.floor(lit) > 0.45) continue;
    g.fillStyle = (row + column) % 4 ? "#d8d8da" : "#a1a1a4";
    g.fillRect(8 + column * 17, 8 + row * 15, 9, 8);
  }
  const lines = new THREE.CanvasTexture(face);
  lines.colorSpace = THREE.SRGBColorSpace;
  const cell = 24, reach = compact ? 9 : 13, most = (reach * 2 + 1) ** 2;
  const slabs = new THREE.InstancedMesh(new THREE.BoxGeometry(1, 1, 1).translate(0, 0.5, 0),
    new THREE.MeshStandardMaterial({ color: 0x17171c, metalness: 0.5, roughness: 0.5, emissive: 0xffffff, emissiveMap: lines, emissiveIntensity: 0.45 }), most);
  slabs.frustumCulled = false;
  scene.add(slabs);
  const hash = (x, z, salt) => { const v = Math.sin(x * 127.1 + z * 311.7 + salt * 74.7) * 43758.5453; return v - Math.floor(v); };
  // Stands of evergreens follow the foothills. The tiles use world-space
  // seeds so the same grove stays put during both the outbound and return trip.
  const trees = new THREE.InstancedMesh(new THREE.ConeGeometry(1,1,7).translate(0,.5,0),
    new THREE.MeshStandardMaterial({ color: 0x3b3b40, roughness: 1, flatShading: true }), 2400);
  trees.frustumCulled = false;
  scene.add(trees);
  const pose = new THREE.Object3D();
  let cellX = NaN, cellZ = NaN;
  function placeSlabs(cx, cz) {
    let used = 0, planted = 0;
    pose.rotation.set(0,0,0);
    for (let i = cx - reach; i <= cx + reach; i++) for (let j = cz - reach; j <= cz + reach; j++) {
      const x = (i + (hash(i, j, 2) - .5)*.55)*cell, z = (j + (hash(i, j, 3) - .5)*.55)*cell;
      const road = roadDistance(x,z), level = height(x,z);
      if (Math.hypot(wrap(x - ROAD_X),wrap(z - ROAD_Z)) < 65 || coreDistance(x,z) < 101) continue;
      if (road > 9 && road < 40 && level < 1.6 && hash(i,j,1) < .48) {
        const tall = 4 + hash(i,j,4)**2 * 7;
        pose.position.set(x,level-1,z);
        pose.rotation.y = Math.round(hash(i,j,5)*4)*Math.PI/2;
        pose.scale.set(7+tall*.22,tall,5+tall*.15);
        pose.updateMatrix();
        slabs.setMatrixAt(used++,pose.matrix);
      } else if (road < 114 && hash(i,j,7) < .62 && Math.hypot(i-cx,j-cz)<8) {
        for(let n=0;n<6;n++){
          const tx=x+17*(hash(i,j,n+11)-.5), tz=z+17*(hash(j,i,n+21)-.5);
          if(roadDistance(tx,tz)<6 || coreDistance(tx,tz)<99) continue;
          const y=height(tx,tz), h=3+hash(i,j,n+31)*5;
          pose.rotation.y=n;
          for(let layer=0;layer<2;layer++) {
            const r=h*(.30-.095*layer);
            pose.position.set(tx,y-1+layer*h*.48,tz);
            pose.scale.set(r,h*(.93-.25*layer),r);
            pose.updateMatrix();
            trees.setMatrixAt(planted++,pose.matrix);
          }
        }
      }
    }
    trees.count=planted;
    trees.instanceMatrix.needsUpdate=true;
    slabs.count=used;
    slabs.instanceMatrix.needsUpdate=true;
  }
  // Small delivery drones share the roads with the ground traffic. Reuse the
  // same geometry for each fleet, including the paired lights on the visor.
  function fleet(shape, material) {
    const mesh = new THREE.InstancedMesh(shape, material, 28);
    mesh.frustumCulled = false;
    scene.add(mesh);
    return mesh;
  }
  const body = fleet(new THREE.SphereGeometry(1,12,8).scale(1.15,.79,.86),
    new THREE.MeshStandardMaterial({color:0xb5b5bb,metalness:.48,roughness:.34}));
  const visor = fleet(new THREE.BoxGeometry(1.48,.86,.58).translate(0,0,.56),
    new THREE.MeshStandardMaterial({color:0x141415}));
  const eyes = [-1,1].map(side=>fleet(new THREE.BoxGeometry(.18,.32,.08).translate(side*.32,0,.88),
    new THREE.MeshBasicMaterial({color:0xb5f6ce})));
  const rotors = [-1,1].map(side=>fleet(new THREE.TorusGeometry(.62,.095,4,14)
    .rotateX(Math.PI/2).translate(side*1.48,.28,0),new THREE.MeshStandardMaterial({color:0x737379})));
  const fleetParts=[body,visor,...eyes,...rotors];
  function deliver(focus,eye,time) {
    let used=0;
    for(const alongX of [false,true]){
      const base=alongX?ROAD_Z:ROAD_X, center=alongX?focus.x:focus.z;
      const street=base+Math.round(((alongX?focus.z:focus.x)-base)/PERIOD)*PERIOD;
      for(const dir of [-1,1]){
        const start=dir*(time*6.4+23)+street*.48;
        const mid=Math.round((center-start)/56);
        for(let i=mid-3;i<=mid+3;i++){
          const along=start+i*56, across=street+dir*(alongX?-1.65:1.65);
          const x=alongX?along:across, z=alongX?across:along;
          if(coreDistance(x,z)<100 || Math.hypot(x-focus.x,z-focus.z)>150) continue;
          pose.position.set(x,(alongX?6:9)+.62*Math.sin(time+i),z);
          // Keep traffic away from the lens during camera flights.
          const distance=pose.position.distanceTo(eye);
          if (distance<=12) continue;
          pose.scale.setScalar(THREE.MathUtils.smoothstep(distance,12,20));
          pose.rotation.set(-.28,alongX?dir*Math.PI/2:dir>0?0:Math.PI,0,"YXZ");
          pose.updateMatrix();
          for(const part of fleetParts) part.setMatrixAt(used,pose.matrix);
          used++;
        }
      }
    }
    for(const part of fleetParts) {part.count=used;part.instanceMatrix.needsUpdate=true;}
  }

  return {
    update(focus, eye, time, showTraffic) {
      ground.material.uniforms.uTime.value = time;
      for (const part of fleetParts) part.visible=showTraffic;
      if (showTraffic) deliver(focus,eye,time);
      // Snap to the mesh's own cells so the ground does not swim as it follows
      ground.position.set(Math.round(eye.x / step) * step, 0, Math.round(eye.z / step) * step);
      sky.position.copy(eye);
      stars.position.copy(eye);
      const cx = Math.round(eye.x / cell), cz = Math.round(eye.z / cell);
      if (cx !== cellX || cz !== cellZ) { cellX = cx; cellZ = cz; placeSlabs(cx, cz); }
    },
  };
}

// The agents: small flying bots with a face. There are four, and each tour has its own:
//   scout   a round bot head with a visor        the short version, the platform, "Set the rules"
//   bee     a striped bee with beating wings     "Give context": it collects what your team knows
//   watch   a camera drone with four rotors      "Control the work": it keeps an eye on agents
//   orbit   a sphere inside a turning ring       "Repeat and prove": it goes over everything twice
// A drone glides to its target and leans into the turn; tick() does all of it, so setting target is
// enough to make one fly. A drone of scale 1 is about 1.6 units wide and faces +z.

import * as THREE from "./vendor/three/three.module.min.js";

export const KINDS = { scout: "Scout", bee: "Bee", watch: "Watch", orbit: "Orbit" };

export function createDrones({ glow, mesh, rbox }) {
  const shell = new THREE.MeshStandardMaterial({ color: 0xe6e7ec, metalness: 0.15, roughness: 0.35 });
  const dark = new THREE.MeshStandardMaterial({ color: 0x17181d, metalness: 0.5, roughness: 0.35 });
  const visor = new THREE.MeshStandardMaterial({ color: 0x050507, metalness: 0.18, roughness: 0.56 });
  const wing = new THREE.MeshBasicMaterial({ color: 0xe4e4e6, transparent: true, opacity: 0.35, side: THREE.DoubleSide, depthWrite: false });
  const ball = (r, material, x, y, z, sx = 1, sy = 1, sz = 1) => { const node = mesh(new THREE.SphereGeometry(r, 20, 14), material, x, y, z); node.scale.set(sx, sy, sz); return node; };
  const all = [];

  /** A visor with two eyes. The eyes take the colour of the last verdict. */
  function face(parent, light, y, z, w = 0.78, h = 0.4) {
    parent.add(mesh(rbox(w, h, 0.16, 0.08, 5), visor, 0, y, z));
    const eyes = [-1, 1].map((side) => mesh(new THREE.CapsuleGeometry(0.055, 0.09, 6, 14), light, side * w * 0.2, y, z + 0.09));
    parent.add(...eyes);
    return eyes;
  }
  const BUILD = {
    // Floating assistants on the homepage. The tour keeps its own characters.
    assistant(body, light) {
      light.toneMapped = false;
      light.color.set(0xbff5ff);
      const head = new THREE.Group();
      head.position.y = .33;
      body.add(head);
      head.add(
        mesh(rbox(1.09,.76,.76,.29,5), shell),
        mesh(rbox(.99,.6,.4,.195,5), dark, 0,-.014,.207),
        mesh(rbox(.94,.55,.38,.185,5), visor, 0,-.014,.235)
      );
      const eyes = [], arms = [];
      for (const side of [-1,1]) {
        const eye = mesh(rbox(.096,.188,.05,.025), light, side*.187,0,.428);
        eye.rotation.z = -side*.13;
        eyes.push(eye);
        head.add(eye, ball(.145,dark,side*.53,0,0,.44,1,1),
          ball(.105,shell,side*.562,0,0,.43,1,1));

        const arm = new THREE.Group();
        arm.position.set(side*.38,-.225,0);
        arm.add(ball(.115,dark,0,0,0),
          mesh(rbox(.2,.355,.245,.098),shell,0,-.176,0),
          ball(.09,dark,0,-.367,0,1,1.18,1));
        body.add(arm);
        arms.push(arm);
      }
      body.add(
        mesh(rbox(.33,.2,.33,.09), dark, 0,-.1,0),
        mesh(rbox(.69,.49,.49,.195,5), shell, 0,-.364,0),
        mesh(rbox(.43,.135,.34,.067), dark, 0,-.602,0),
        mesh(rbox(.26,.03,.21,.015), light, 0,-.674,0),
        ball(.137,visor,0,-.34,.226,1,1,.34)
      );
      // A four-point light inset in the chest.
      for (const angle of [0,Math.PI/2]) {
        const ray = mesh(new THREE.OctahedronGeometry(.1), light, 0,-.34,.276);
        ray.scale.set(.32,1,.15);
        ray.rotation.z = angle;
        body.add(ray);
      }
      function move(time) {
        head.rotation.set(.035*Math.cos(time*1.4),.19*Math.sin(time*.83),.055*Math.sin(time));
        arms.forEach((arm,i)=>{
          arm.rotation.z = (i ? 1 : -1)*(.33+.13*Math.sin(time*1.65+i));
          arm.rotation.x = -.32+.26*Math.cos(time*1.65+i*Math.PI);
        });
      }
      move(0);
      return { eyes, move };
    },
    scout(body, light) {
      body.add(mesh(rbox(1.15, 0.92, 0.86, 0.36, 4), shell));
      const eyes = face(body, light, 0.02, 0.4, .89, .52);
      for (const side of [-1, 1]) { body.add(ball(0.17, dark, side * 0.62, 0.02, 0, 0.6, 1, 1)); const fan = mesh(new THREE.TorusGeometry(0.2, 0.05, 8, 28), dark, side * 0.82, 0.02, 0); fan.rotation.x = Math.PI / 2; body.add(fan); }
      body.add(mesh(new THREE.CylinderGeometry(0.02, 0.02, 0.28, 8), dark, 0, 0.58, 0), ball(0.07, light, 0, 0.75, 0));
      const jet = mesh(new THREE.TorusGeometry(0.2, 0.035, 8, 28), light, 0, -0.48, 0); jet.rotation.x = Math.PI / 2; body.add(jet);
      return { eyes };
    },
    bee(body, light) {
      // The bee is a single capsule head. The stripes wrap its rear shell.
      body.add(ball(.54, shell, 0, 0, 0, 1.16, .96, .96));
      for(const z of [-.24, -.04]) {
        const rim=mesh(new THREE.TorusGeometry(z<-.1?.45:.51,.047,8,36),dark,0,0,z);
        rim.scale.x=1.2;
        body.add(rim);
      }
      const eyes = face(body, light, .015, .44, .88, .45);
      for (const side of [-1, 1]) { const feeler = mesh(new THREE.CylinderGeometry(0.018, 0.018, 0.32, 6), dark, side * 0.16, 0.52, 0.42); feeler.rotation.z = -side * 0.35; body.add(feeler, ball(0.05, light, side * 0.215, 0.68, 0.42)); }
      const wings = [-1, 1].map((side) => { const root = new THREE.Group(); root.position.set(side * 0.32, 0.2, -.14); const leaf = mesh(new THREE.CircleGeometry(0.42, 28), wing, side * 0.44, 0, 0); leaf.scale.set(1.15, 0.6, 1); leaf.rotation.x = -Math.PI / 2 + 0.5; root.add(leaf); body.add(root); return root; });
      return { eyes, move: (time) => wings.forEach((root, side) => { root.rotation.z = (side ? 1 : -1) * (0.35 + Math.sin(time * 19) * 0.34); }) };
    },
    watch(body, light) {
      body.add(mesh(rbox(0.86, 0.6, 0.72, 0.24, 6), shell));
      const lens = mesh(new THREE.CylinderGeometry(0.27, 0.3, 0.2, 36).rotateX(Math.PI / 2), dark, 0, -0.02, 0.4);
      const iris = mesh(new THREE.TorusGeometry(0.2, 0.03, 10, 40), light, 0, -0.02, 0.51), pupil = ball(0.085, light, 0, -0.02, 0.5, 1, 1, 0.5);
      body.add(lens, iris, pupil);
      const rotors = [];
      for (const x of [-1, 1]) for (const z of [-1, 1]) { const arm = mesh(rbox(0.5, 0.07, 0.09, 0.03), dark, x * 0.52, 0.18, z * 0.28); arm.rotation.y = -x * z * 0.5; const disc = mesh(new THREE.CircleGeometry(0.32, 28).rotateX(-Math.PI / 2), wing, x * 0.78, 0.33, z * 0.42), blade = mesh(rbox(0.6, 0.015, 0.05, 0.007), dark, x * 0.78, 0.32, z * 0.42); rotors.push(blade); body.add(arm, mesh(new THREE.CylinderGeometry(0.06, 0.07, 0.16, 12), dark, x * 0.78, 0.24, z * 0.42), disc, blade); }
      return { eyes: [pupil], move: (time) => rotors.forEach((blade, index) => { blade.rotation.y = time * 26 * (index % 2 ? 1 : -1); }) };
    },
    orbit(body, light) {
      body.add(ball(0.52, shell, 0, 0, 0));
      const eyes = face(body, light, 0.03, 0.44, 0.68, 0.36);
      const ring = mesh(new THREE.TorusGeometry(0.84, 0.045, 10, 72), dark), dot = ball(0.09, light, 0.84, 0, 0), tilt = new THREE.Group(), turn = new THREE.Group();
      ring.rotation.x = dot.rotation.x = Math.PI / 2;
      turn.add(ring, dot); tilt.rotation.set(0.35, 0, 0.3); tilt.add(turn); body.add(tilt);
      return { eyes, move: (time) => { turn.rotation.y = time * 1.6; } };
    },
  };

  function drone(kind, scale = 1) {
    const group = new THREE.Group(), body = new THREE.Group(), light = glow(0xffffff);
    group.scale.setScalar(scale);
    group.add(body);
    const { eyes, move } = BUILD[kind](body, light);
    const entry = { kind, group, light, target: new THREE.Vector3(), speed: 5, phase: all.length * 1.7, eyes, move, body, heading: 0 };
    all.push(entry);
    return entry;
  }
  const before = new THREE.Vector3();
  function tick(dt, time, still) {
    for (const d of all) {
      if (!d.group.visible) continue;
      const p = d.group.position;
      before.copy(p);
      p.lerp(d.target, still ? 1 : 1 - Math.exp(-dt * d.speed));
      const vx = (p.x - before.x) / Math.max(dt, 0.001), vz = (p.z - before.z) / Math.max(dt, 0.001), ease = still ? 1 : 1 - Math.exp(-dt * 4.4);
      d.body.rotation.z += (THREE.MathUtils.clamp(-vx * 0.04, -0.35, 0.35) - d.body.rotation.z) * ease;
      // A patrolling drone looks where it flies, and at a building when it stops; a guide looks at you, and turns a little to its work
      const heading = d.patrol ? (Math.hypot(vx, vz) > 1 ? Math.atan2(vx, vz) : Math.PI) : THREE.MathUtils.clamp(vx * 0.08, -0.6, 0.6);
      d.heading += Math.atan2(Math.sin(heading - d.heading), Math.cos(heading - d.heading)) * ease;
      d.body.rotation.y = d.heading;
      d.body.position.y = still ? 0 : Math.sin(time * 1.65 + d.phase) * 0.047;
      const blink = Math.min(1, Math.abs((time+d.phase)%4.6 - .14)/.14);
      for (const eye of d.eyes) eye.scale.y = still ? 1 : .15+.85*THREE.MathUtils.smoothstep(blink,0,1);
      if (d.move && !still) d.move(time + d.phase);
    }
  }
  return { drone, tick };
}

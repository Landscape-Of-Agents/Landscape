// Copy the parts of three.js the landing page imports into public/vendor (npm run vendor).
// Relative imports keep the site compatible with the self-only script policy.
const fs = require("node:fs");
const path = require("node:path");
const from = path.join(__dirname, "node_modules", "three");
const to = path.join(__dirname, "public", "vendor", "three");
const files = [
  "build/three.module.min.js", "build/three.core.min.js", "LICENSE",
  "examples/jsm/controls/OrbitControls.js", "examples/jsm/geometries/RoundedBoxGeometry.js",
  "examples/jsm/environments/RoomEnvironment.js",
];
for (const file of files) {
  const target = path.join(to, file.replace(/^examples\/jsm\//, "addons/").replace(/^build\//, ""));
  fs.mkdirSync(path.dirname(target), { recursive: true });
  const source = path.join(from, file);
  if (file.startsWith("examples/")) {
    const code = fs.readFileSync(source, "utf8").replaceAll("from 'three'", "from '../../three.module.min.js'");
    fs.writeFileSync(target, code);
  } else fs.copyFileSync(source, target);
}
console.log("copied " + files.length + " files to public/vendor/three");

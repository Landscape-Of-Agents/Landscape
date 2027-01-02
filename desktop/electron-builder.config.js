const fs = require("node:fs");
const path = require("node:path");

const root = __dirname;
const cargo = fs.readFileSync(path.join(root, "..", "Cargo.toml"), "utf8");
const version = cargo.match(/^version\s*=\s*"([^"]+)"/m)?.[1];
const craneDirectory = path.join(root, "bundle");
const craneBinary = path.join(craneDirectory, process.platform === "win32" ? "crane.exe" : "crane");
const craneVersion = path.join(craneDirectory, "crane-version.txt");

if (!version || !fs.existsSync(craneBinary) || !fs.existsSync(craneVersion)) {
  throw new Error("Package the matching Crane binary and crane-version.txt in desktop/bundle first.");
}

const platformName = process.platform === "win32"
  ? "Windows-Setup"
  : process.platform === "darwin"
    ? `macOS-${process.arch === "arm64" ? "apple-silicon" : "intel"}`
    : "Linux";
const extension = process.platform === "win32" ? "exe" : process.platform === "darwin" ? "pkg" : "deb";

module.exports = {
  appId: "cloud.agentslandscape.desktop",
  productName: "Landscape",
  directories: {
    output: path.join(root, "..", "downloads")
  },
  files: [
    "main.js",
    "preload.js",
    "store.js",
    "connections.js",
    "copilot.js",
    "copilot-packages.json",
    "oauth.js",
    "runtime.js",
    "updates.js",
    "index.html",
    "renderer.js",
    "logo.svg",
    "logo.png",
    "workspace-tools.js",
    "projects.js",
    "memory.js",
    "edits.js",
    "teams.js",
    "github.js",
    "workspace.js",
    "project-ui.js",
    "styles.css",
    "package.json",
    "node_modules/**/*"
  ],
  extraResources: [
    { from: craneDirectory, to: "crane" },
    ...(fs.existsSync(path.join(root, "google-client.json"))
      ? [{ from: path.join(root, "google-client.json"), to: "google-client.json" }]
      : [])
  ],
  extraMetadata: { version },
  artifactName: `Landscape-${platformName}.${extension}`,
  asar: true,
  npmRebuild: true,
  publish: null,
  win: {
    icon: path.join(root, "landscape.ico"),
    target: [{ target: "nsis", arch: ["x64"] }]
  },
  nsis: {
    oneClick: false,
    perMachine: false,
    allowToChangeInstallationDirectory: true,
    createDesktopShortcut: true,
    createStartMenuShortcut: true,
    shortcutName: "Landscape"
  },
  mac: {
    icon: path.join(root, "landscape.icns"),
    category: "public.app-category.developer-tools",
    target: [{ target: "pkg", arch: [process.arch === "arm64" ? "arm64" : "x64"] }]
  },
  pkg: {
    installLocation: "/Applications"
  },
  linux: {
    icon: path.join(root, "logo.png"),
    category: "Development",
    target: [{ target: "deb", arch: ["x64"] }]
  },
  deb: {
    maintainer: "Landscape of Agents"
  }
};

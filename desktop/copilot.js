const fs = require("node:fs/promises");
const path = require("node:path");
const {createHash} = require("node:crypto");
const tar = require("tar");
const packages = require("./copilot-packages.json");

async function ensureCopilot(directory) {
  const pkg = packages[`${process.platform}-${process.arch}`];
  if (!pkg) throw new Error("Copilot is unavailable on this platform.");
  const name = process.platform === "win32" ? "copilot.exe" : "copilot";
  const root = path.join(directory, "providers", "copilot");
  const dest = path.join(root, pkg.version);
  const binary = path.join(dest, name);
  try { await fs.access(binary); return binary; } catch {}
  await fs.mkdir(root, {recursive:true});
  const staging = await fs.mkdtemp(path.join(root, "install-"));
  try {
    const response = await fetch(pkg.resolved, {signal:AbortSignal.timeout(180000)});
    if (!response.ok) throw new Error("Could not download the GitHub Copilot runtime.");
    const bytes = Buffer.from(await response.arrayBuffer());
    if ("sha512-" + createHash("sha512").update(bytes).digest("base64") !== pkg.integrity) throw new Error("Copilot download verification failed.");
    const archive = path.join(staging, "package.tgz");
    await fs.writeFile(archive, bytes);
    await tar.x({cwd:staging,file:archive,strip:1,filter:(entry, item) =>
      item.type === "File" && [name,"LICENSE.md","Unicode.LICENSE.txt"].includes(entry.replace(/^package\//,"")) && entry.startsWith("package/")});
    await fs.chmod(path.join(staging,name),0o755);
    await fs.unlink(archive);
    try { await fs.rename(staging,dest); } catch (error) {
      if (!["ENOTEMPTY","EEXIST"].includes(error.code)) throw error;
      await fs.access(binary);
    }
    return binary;
  } finally { await fs.rm(staging,{recursive:true,force:true}); }
}
module.exports = {ensureCopilot};

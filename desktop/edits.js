const fs = require("node:fs/promises");
const path = require("node:path");
const crypto = require("node:crypto");
const { promisify } = require("node:util");
const execute = promisify(require("node:child_process").execFile);
const maxBytes = 24000;
const digest = bytes => crypto.createHash("sha256").update(bytes).digest("hex");

function checkedName(name) {
  if (typeof name !== "string" || !/^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,119}\.(js|ts|jsx|tsx|rs|py|go|java|css|html|md|txt|rst)$/i.test(name)) {
    throw new Error("Select a supported source or documentation file at the root of the authorized folder.");
  }
  return name;
}

async function scopedFile(crane,root,name,access,signal) {
  checkedName(name);
  if (await fs.realpath(root) !== root || !(await fs.lstat(path.join(root,".crane"))).isDirectory()) throw new Error("Connect a governed repository root.");
  const file = path.join(root,name);
  if (await fs.realpath(file) !== file) throw new Error("Linked files cannot be edited.");
  const before = await fs.lstat(file);
  if (!before.isFile() || before.nlink !== 1 || before.size > maxBytes) throw new Error("Choose a regular source file under 24 KB.");
  const {stdout} = await execute(crane,["scope","resolve",access,name,"--json"],{cwd:root,signal,timeout:20000,maxBuffer:262144,windowsHide:true});
  const decision = JSON.parse(stdout);
  if (decision.decision !== "ALLOW" || decision.integrity_ok !== true || decision.resource?.location !== "repository" ||
    decision.resource.path !== name || decision.resource.tracking !== "tracked") throw new Error("Crane denied access or could not confirm tracked scope.");
  const handle = await fs.open(file,"r");
  try {
    const bytes = Buffer.alloc(maxBytes+1);
    const {bytesRead} = await handle.read(bytes,0,bytes.length,0);
    const data = bytes.subarray(0,bytesRead);
    if (bytesRead > maxBytes || data.includes(0) || crypto.createHash("sha512").update(data).digest("hex").slice(0,32) !== decision.resource.content_digest) {
      throw new Error("The approved file changed or is not a supported text file.");
    }
    const body = data.toString("utf8");
    if (!Buffer.from(body).equals(data)) throw new Error("The file must be UTF-8 text.");
    return body;
  } finally {await handle.close();}
}

function replacement(reply) {
  const fence = /^\x60\x60\x60[\w+-]*\r?\n([\s\S]*\n)\x60\x60\x60\s*$/.exec(reply);
  const text = fence ? fence[1] : reply;
  if (!text.trim() || Buffer.byteLength(text)>maxBytes || text.includes("\0")) throw new Error("The proposed replacement must be at most 24 KB of text.");
  return text;
}

function unifiedDiff(name,original,updated) {
  checkedName(name);
  const lines = body => body.match(/[^\n]*\n|[^\n]+$/g) || [];
  const before = lines(original), after = lines(updated);
  let start=0, tail=0;
  while(start<before.length && start<after.length && before[start]===after[start])start++;
  if(start===before.length && start===after.length)return "";
  while(tail<before.length-start && tail<after.length-start && before[before.length-1-tail]===after[after.length-1-tail])tail++;
  const from=Math.max(0,start-3), endBefore=before.length-Math.max(0,tail-3), endAfter=after.length-Math.max(0,tail-3);
  const header=["--- a/"+name,"+++ b/"+name,`@@ -${before.length?from+1:0},${endBefore-from} +${after.length?from+1:0},${endAfter-from} @@`].join("\n")+"\n";
  const block=(prefix,rows)=>rows.map(row=>prefix+row+(row.endsWith("\n")?"":"\n\\ No newline at end of file\n")).join("");
  return header+block(" ",before.slice(from,start))+block("-",before.slice(start,before.length-tail))+
    block("+",after.slice(start,after.length-tail))+block(" ",after.slice(after.length-tail,endAfter));
}

async function applyChange(crane,item,check,signal) {
  if (process.platform !== "linux") throw new Error("Applying a protected edit requires the Linux Crane isolated worker.");
  const options = {cwd:item.folder,timeout:60000,maxBuffer:524288,windowsHide:true,signal};
  async function command(args) {
    const {stdout} = await execute(crane,args,options);
    return JSON.parse(stdout);
  }
  async function verifyOriginal() {
    const current = await scopedFile(crane,item.folder,item.filename,"write",signal);
    if (current !== item.original) throw new Error("The original changed. Prepare a new proposal to review its differences.");
    check();signal.throwIfAborted();
  }
  await verifyOriginal();
  const staging = await fs.mkdtemp("/tmp/landscape-edit-");
  let session;
  try {
    const payload = path.join(staging,"replacement.txt");
    await fs.writeFile(payload,item.replacement,{mode:0o600,flag:"wx"});
    check();
    const lease = await command(["session","start","--agent","generic","--task","landscape-"+item.id,"--mode","isolated","--ttl","2m","--scope",item.filename,"--json"]);
    session = lease.refs?.session;
    if (!session || !/^[a-zA-Z0-9_-]+$/.test(session)) throw new Error("Crane could not admit the isolated session.");
    check();
    const ran = await command(["session","run",session,"--no-promote","--expose",staging,"--json","--","/bin/cp","--",payload,"./"+item.filename]);
    if (ran.data?.execution !== "SUCCESS") throw new Error("Crane did not complete the isolated edit.");
    await verifyOriginal();
    const promoted = await command(["session","promote",session,"--json"]);
    const result = await scopedFile(crane,item.folder,item.filename,"read",signal);
    if (result !== item.replacement || !promoted.reason_codes?.includes("PROMOTED")) throw new Error("Promotion could not be verified. Review the checkout and Crane evidence.");
    return {session,before:digest(item.original),after:digest(result),receipt:promoted};
  } finally {
    if (session && /^[a-zA-Z0-9_-]+$/.test(session)) {
      await execute(crane,["session","revoke",session,"--reason","Desktop edit finished"],{cwd:item.folder,timeout:10000,windowsHide:true}).catch(()=>{});
    }
    await fs.rm(staging,{recursive:true,force:true});
  }
}

module.exports = { scopedFile, replacement, applyChange, checkedName, unifiedDiff };

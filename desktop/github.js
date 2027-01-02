const namePattern = /^[a-z0-9][a-z0-9-]{0,38}\/[a-z0-9_.-]{1,100}$/i;

function repoName(value) {
  if (typeof value!=="string" || !namePattern.test(value) || value.split("/").some(part=>part==="."||part==="..")) throw new Error("Enter a GitHub repository as owner/name.");
  return value;
}

async function request(path,key) {
  const res=await fetch("https://api.github.com"+path,{
    headers:{Authorization:"Bearer "+key,Accept:"application/vnd.github+json","User-Agent":"Landscape-Desktop"},
    redirect:"error",signal:AbortSignal.timeout(20000)
  });
  if(!res.ok)throw new Error("GitHub returned HTTP "+res.status+". Check token permissions and repository access.");
  return res.json();
}

async function verifyEmail(key,email) {
  if(!email || typeof key!=="string" || !key.trim() || key.length>4096)throw new Error("Use a token for your verified Landscape email.");
  const addresses=await request("/user/emails?per_page=100",key);
  if(!addresses.some(a=>a.verified===true && a.email?.toLowerCase()===email.toLowerCase()))throw new Error("GitHub could not verify the email used for Landscape sign-in.");
}

async function repoAccess(key,value) {
  const name=repoName(value);
  const repo=await request("/repos/"+name,key);
  if(repo.full_name?.toLowerCase()!==name.toLowerCase())throw new Error("The repository identity changed.");
  return repo.full_name;
}

async function pullPage(key,name,number,page) {
  repoName(name);
  if(!Number.isSafeInteger(page)||page<1 || page>1000 || (number!=null && (!Number.isSafeInteger(number)||number<=0)))throw new Error("Invalid pull request or page.");
  const suffix=number==null?"/pulls?state=open":"/pulls/"+number+"/files?";
  const rows=await request("/repos/"+name+suffix+(number==null?"&":"")+"per_page=30&page="+page,key);
  return number==null ? rows.map(p=>({number:p.number,title:p.title,author:p.user?.login,base:p.base.sha,head:p.head.sha})) :
    rows.map(f=>({filename:f.filename,status:f.status,additions:f.additions,deletions:f.deletions,patch:f.patch || null}));
}
module.exports={repoName,repoAccess,verifyEmail,pullPage};

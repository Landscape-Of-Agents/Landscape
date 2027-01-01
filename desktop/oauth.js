const crypto = require("node:crypto");
const http = require("node:http");

const SCOPES = [
  "openid",
  "https://www.googleapis.com/auth/userinfo.email",
  "https://www.googleapis.com/auth/userinfo.profile"
];

function readClient(filename) {
  if (!filename) return null;
  try {
    const config = require("node:fs").readFileSync(filename, "utf8").replace(/^\uFEFF/, "");
    const client = JSON.parse(config).installed;
    if (!client?.client_id || !client?.client_secret) return null;
    return client;
  } catch {
    return null;
  }
}

async function googleLogin(client, openExternal) {
  if (!client) {
    throw new Error("Google sign-in is not configured in this build. You can create a local account instead.");
  }

  const state = crypto.randomBytes(32).toString("base64url");
  const verifier = crypto.randomBytes(48).toString("base64url");
  const challenge = crypto.createHash("sha256").update(verifier).digest("base64url");
  const server = http.createServer();

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "localhost", resolve);
  });
  const address = server.address();
  const redirectUri = `http://localhost:${address.port}/`;
  let timer;
  const callback = new Promise((resolve, reject) => {
    timer = setTimeout(() => reject(new Error("Google sign-in timed out. Please try again.")), 120_000);
    server.on("request", (request, response) => {
      const callbackUrl = new URL(request.url, redirectUri);
      if (callbackUrl.pathname !== "/" || callbackUrl.searchParams.get("state") !== state) {
        response.writeHead(400, { "content-type": "text/plain; charset=utf-8" });
        response.end("This sign-in request could not be verified. You can close this tab.");
        return;
      }
      const error = callbackUrl.searchParams.get("error");
      const code = callbackUrl.searchParams.get("code");
      response.writeHead(error || !code ? 400 : 200, { "content-type": "text/html; charset=utf-8" });
      response.end("<!doctype html><title>Landscape sign-in</title><p>You can return to Landscape Desktop.</p>");
      clearTimeout(timer);
      if (error || !code) reject(new Error("Google sign-in was not completed."));
      else resolve(code);
    });
  });

  try {
    const authorization = new URL(client.auth_uri || "https://accounts.google.com/o/oauth2/v2/auth");
    authorization.search = new URLSearchParams({
      client_id: client.client_id,
      redirect_uri: redirectUri,
      response_type: "code",
      scope: SCOPES.join(" "),
      state,
      code_challenge: challenge,
      code_challenge_method: "S256",
      access_type: "online"
    }).toString();
    await openExternal(authorization.toString());
    const code = await callback;
    const tokenResponse = await fetch(client.token_uri || "https://oauth2.googleapis.com/token", {
      method: "POST",
      headers: { "content-type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        client_id: client.client_id,
        client_secret: client.client_secret,
        code,
        code_verifier: verifier,
        grant_type: "authorization_code",
        redirect_uri: redirectUri
      }),
      signal: AbortSignal.timeout(20_000)
    });
    if (!tokenResponse.ok) throw new Error("Google could not complete sign-in. Please try again.");
    const token = await tokenResponse.json();
    const userResponse = await fetch("https://openidconnect.googleapis.com/v1/userinfo", {
      headers: { Authorization: `Bearer ${token.access_token}` },
      signal: AbortSignal.timeout(20_000)
    });
    if (!userResponse.ok) throw new Error("Google could not verify this account.");
    const info = await userResponse.json();
    if (!info.email_verified || !info.sub) throw new Error("Google could not verify this account.");
    return info;
  } finally {
    clearTimeout(timer);
    server.close();
  }
}

module.exports = { googleLogin, readClient };

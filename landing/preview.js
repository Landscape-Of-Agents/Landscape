// Serve the same static files as the production build, including ES modules on Windows.
const http = require("node:http");
const fs = require("node:fs");
const path = require("node:path");
const root = path.join(__dirname, "public");
const mime = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".png": "image/png" };
const server = http.createServer((req, res) => {
  const relative = req.url.split("?")[0].slice(1) || "index.html";
  const type = mime[path.extname(relative)];
  if (!type || !/^[\w./-]+$/.test(relative) || relative.includes("..")) {
    res.writeHead(404).end();
    return;
  }
  fs.readFile(path.join(root, relative), (error, data) => {
    if (error) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": type, "Cache-Control": "no-store" });
    res.end(data);
  });
});
server.listen(8000, "127.0.0.1", () => console.log("Preview at http://localhost:8000"));

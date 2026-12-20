// Fast UI iteration: run the listener in a browser at phone size with hot reload.
//
//   npm run web                      # fictional fixture (scripts/visual-server.mjs)
//   MINT_PREVIEW_API=http://127.0.0.1:8098 npm run web   # Rust fixture (npm run visual:rust)
//   MINT_PREVIEW_API=https://music.example.com npm run web # your own server, your own account
//
// Open http://127.0.0.1:8097 and sign in with server http://127.0.0.1:8097,
// demo@example.test / demo. API calls and the bundle share one loopback origin, so the
// listener's same-origin checks hold and no CORS is needed. With a real server, sign in with
// your own account: playing music records history and likes/queue edits are real.
import { spawn } from "node:child_process";
import { createServer, request as httpRequest } from "node:http";
import { request as httpsRequest } from "node:https";
import { connect } from "node:net";
import { connect as connectTls } from "node:tls";

const port = Number(process.env.MINT_PREVIEW_PORT ?? 8097);
const metro = Number(process.env.MINT_METRO_PORT ?? 8081);
const api = new URL(process.env.MINT_PREVIEW_API ?? "http://127.0.0.1:8099");
// A real server is allowed only over HTTPS and only when named explicitly; it holds real accounts.
const remote = !["127.0.0.1", "localhost"].includes(api.hostname);
if (remote && api.protocol !== "https:") throw new Error("Proxy real Mint servers over HTTPS only.");

const children = [];
function run(command, args, env = {}) {
  const child = spawn(command, args, { stdio: "inherit", env: { ...process.env, ...env } });
  children.push(child);
  child.on("exit", code => { if (code) { console.error(`${command} ${args.join(" ")} exited ${code}`); stop(); } });
}
function stop() { for (const child of children) child.kill("SIGTERM"); process.exit(0); }
process.on("SIGINT", stop);
process.on("SIGTERM", stop);

if (!process.env.MINT_PREVIEW_API) run(process.execPath, ["scripts/visual-server.mjs"]);
if (!process.env.MINT_PREVIEW_NO_METRO) {
  run("npx", ["expo", "start", "--web", "--localhost", "--port", String(metro)], { BROWSER: "none" });
}

// <audio> cannot send an Authorization header. Reuse the last fixture bearer for media only.
let bearer = "";
createServer((req, res) => {
  const isApi = req.url.startsWith("/api/");
  const target = isApi ? { host: api.hostname, port: Number(api.port || (remote ? 443 : 80)) } : { host: "127.0.0.1", port: metro };
  const headers = { ...req.headers, host: isApi ? api.host : `${target.host}:${target.port}` };
  if (isApi) {
    if (headers.authorization?.startsWith("Bearer ")) bearer = headers.authorization;
    else if (bearer && /^\/api\/(player\/audio|player\/video|artwork)\//.test(req.url)) headers.authorization = bearer;
    headers.origin = api.origin;
    delete headers.referer;
    delete headers.cookie;
  }
  const request = isApi && remote ? httpsRequest : httpRequest;
  const upstream = request({ ...target, servername: isApi ? api.hostname : undefined, path: req.url, method: req.method, headers }, response => {
    res.writeHead(response.statusCode ?? 502, response.headers);
    response.pipe(res);
  });
  upstream.on("error", () => { res.writeHead(502); res.end(isApi ? "Fixture API is not running." : "Metro is starting…"); });
  req.pipe(upstream);
}).on("upgrade", (req, socket, head) => {
  // Metro hot reload and dev-tools websockets, and the server's live events.
  const live = req.url.startsWith("/ws?");
  const headers = live ? { ...req.headers, host: api.host, origin: api.origin, cookie: undefined } : req.headers;
  const open = !live ? ready => connect(metro, "127.0.0.1", ready)
    : remote ? ready => connectTls({ host: api.hostname, port: Number(api.port || 443), servername: api.hostname, ALPNProtocols: ["http/1.1"] }, ready)
    : ready => connect(Number(api.port || 80), api.hostname, ready);
  const upstream = open(() => {
    upstream.write(`${req.method} ${req.url} HTTP/1.1\r\n${Object.entries(headers).filter(([, v]) => v !== undefined).map(([k, v]) => `${k}: ${v}`).join("\r\n")}\r\n\r\n`);
    upstream.write(head);
    socket.pipe(upstream).pipe(socket);
  });
  upstream.on("error", () => socket.destroy());
  socket.on("error", () => upstream.destroy());
}).listen(port, "127.0.0.1", () => {
  console.log(`\nMint web preview → http://127.0.0.1:${port}  (server: http://127.0.0.1:${port}, demo@example.test / demo)`);
  console.log(`API fixture: ${api.origin}\n`);
});

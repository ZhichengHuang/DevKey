// Linux preview regression. The CONNECT listener terminates TLS in-process,
// never forwards a socket, and only trusts the temporary CA in the child CLI.
const assert = require("node:assert/strict");
const {execFile, execFileSync} = require("node:child_process");
const {mkdtempSync, readFileSync, rmSync, writeFileSync} = require("node:fs");
const {once} = require("node:events");
const {resolve} = require("node:path");
const {promisify} = require("node:util");
const {Miniflare, convertV4MiniflareOptions} = require("miniflare");

const host = "devkey-accounts.example.org";
const origin = "https://" + host;
const args = ["example.org", "plan", "--accounts", "test", "staging",
  "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "28170", "--registration", "approved"];
const paths = ["session", "sessions", "register", "me", "revoke-session",
  "logout-others", "logout", "logout-all"].map(name => "/v1/" + name);
const bin = name => resolve(process.env.CARGO_TARGET_DIR, "debug", "devkey-" + name);
const build = resolve(process.argv[2], "build");

function certificates(cwd) {
  const ssl = (...argv) => execFileSync("openssl", argv, {cwd, stdio: "pipe"});
  ssl("req", "-x509", "-nodes", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
    "-keyout", "ca.key", "-out", "ca.crt", "-days", "1", "-subj", "/CN=DevKey test",
    "-addext", "basicConstraints=critical,CA:TRUE");
  ssl("req", "-new", "-nodes", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
    "-keyout", "site.key", "-out", "site.csr", "-subj", "/CN=" + host);
  writeFileSync(resolve(cwd, "ext"), "subjectAltName=DNS:" + host + "\nextendedKeyUsage=serverAuth\n");
  ssl("x509", "-req", "-in", "site.csr", "-out", "site.crt", "-days", "1",
    "-CA", "ca.crt", "-CAkey", "ca.key", "-CAcreateserial", "-extfile", "ext");
  return {key: readFileSync(resolve(cwd, "site.key")), cert: readFileSync(resolve(cwd, "site.crt"))};
}

async function run(cwd) {
  execFileSync(bin("site"), ["prepare", ...args], {cwd, env: {}});
  const tls = certificates(cwd);
  // Deliberately leave D1 empty. Every rejection must precede account queries.
  const mf = new Miniflare(convertV4MiniflareOptions({
    modules: [{type: "ESModule", path: resolve(build, "index.js")},
      {type: "CompiledWasm", path: resolve(build, "index_bg.wasm")}],
    modulesRoot: build, compatibilityDate: "2026-03-01", host: "127.0.0.1", cf: false,
    bindings: {AUDIENCE: origin, REGISTRATION: "approved"}, d1Databases: ["DB"],
    ratelimits: {AUTH_LIMIT: {namespace_id: "28170", simple: {limit: 30, period: 60}}},
    outboundService() { throw Error("unexpected outbound request"); }
  }));
  const seen = [];
  let block = false;
  const https = require("node:https").createServer(tls, async (req, res) => {
    assert.equal(req.socket.servername, host);
    assert.equal(req.headers.host, host);
    assert.equal(req.method, "POST");
    assert.equal(req.url, paths[seen.length]);
    seen.push(req.url);
    for (const key of ["authorization", "cookie", "proxy-authorization"])
      assert.equal(req.headers[key], undefined);
    let body = "";
    for await (const chunk of req) body += chunk;
    assert.equal(body, "{}");
    if (block && req.url === "/v1/register") {
      res.writeHead(403, {"cache-control": "no-store"}).end("private firewall data");
      return;
    }
    const headers = {...req.headers, "cf-connecting-ip": "192.0.2.1"};
    const reply = await mf.dispatchFetch(origin + req.url, {method: "POST", headers, body});
    res.writeHead(reply.status, Object.fromEntries(reply.headers)).end(await reply.text());
  });
  const proxy = require("node:http").createServer();
  proxy.on("connect", (req, socket, head) => {
    assert.equal(req.url, host + ":443");
    assert.equal(req.headers["proxy-authorization"], undefined);
    assert.equal(head.length, 0);
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    https.emit("connection", socket);
  });
  try {
    await mf.ready;
    proxy.listen(0, "127.0.0.1");
    await once(proxy, "listening");
    async function check(flags, count, failure, trusted = true) {
      seen.length = 0;
      const env = {HTTPS_PROXY: "http://127.0.0.1:" + proxy.address().port};
      if (trusted) env.SSL_CERT_FILE = resolve(cwd, "ca.crt");
      const result = await promisify(execFile)(bin("accounts"),
        ["check-https", ...flags, ...args], {cwd, env, timeout: 20000}).catch(e => e);
      assert.deepEqual(seen, paths.slice(0, count), result.stderr);
      if (failure) {
        assert.ok(result.code > 0);
        assert.equal(result.stdout, "");
        assert.match(result.stderr, failure);
        assert.doesNotMatch(result.stderr, /private firewall data/);
      } else {
        assert.equal(result.code, undefined, result.stderr);
        const msg = "check-https verified. host=" + host + " login=400 sessions=403 cache=no-store";
        assert.equal(result.stdout.trim(), msg + (count === 8 ? " account-routes=8" : ""));
      }
    }
    const all = ["--remote", "--all-routes"];
    await check(["--local", "--all-routes"], 0, /Usage/);
    await check(all, 0, /TLS/, false);
    await check(["--remote"], 2);
    await check(all, 8);
    block = true;
    await check(all, 3, /Failed account route: \/v1\/register/);
    console.log("Verified two and eight account routes over local TLS, untrusted CA and blocked registration.");
  } finally {
    proxy.close();
    await mf.dispose();
  }
}

const cwd = mkdtempSync(resolve(require("node:os").tmpdir(), "devkey-account-routes-"));
run(cwd).finally(() => rmSync(cwd, {recursive: true, force: true}));

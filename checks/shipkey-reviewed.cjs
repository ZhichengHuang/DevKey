// Verify the ShipKey sk1 wire format at the private Worker boundary.
// All accounts, databases, signing keys and provider responses are synthetic.
// The grant shape and approval contract are specific to DevKey.
"use strict";
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { createHash, randomBytes } = require("node:crypto");
const { resolve } = require("node:path");
const { stripTypeScriptTypes } = require("node:module");
const { Miniflare, Response, convertV4MiniflareOptions } = require("miniflare");
const [reference, root] = process.argv.slice(2);
assert(reference && root, "expected pinned ShipKey source and unpacked DevKey gateway");
const hash = (s, fmt = "hex") => createHash("sha256").update(s).digest(fmt);
const limit = (namespace_id) => ({ namespace_id, simple: { limit: 60, period: 60 } });
const endpoints = {
  ark: "https://ark.cn-beijing.volces.com/api/v3/chat/completions",
  openai: "https://api.openai.com/v1/chat/completions",
  xai: "https://api.x.ai/v1/chat/completions",
  deepseek: "https://api.deepseek.com/v1/chat/completions",
  openrouter: "https://openrouter.ai/api/v1/chat/completions",
};
async function run() {
  const bytes = readFileSync(resolve(reference, "packages/gateway/src/token.ts"));
  assert.equal(hash(bytes), "4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77");
  const source = stripTypeScriptTypes(bytes.toString());
  const { signGrantToken, verifyGrantToken, parseKeyRules } = await import(
    "data:text/javascript;base64," + Buffer.from(source).toString("base64")
  );
  let count = 0,
    accepted = 0;
  for (const provider of Object.keys(endpoints))
    for (const d1 of [true, false]) {
      const host = "private.example.org",
        aud = "https://" + host + "/" + provider + (provider === "ark" ? "/api/v3/chat/completions" : "/v1/chat/completions");
      const model = provider === "openrouter" ? "org/sample" : "sample";
      const p = [provider, "devkey-reviewed-text-v1"];
      const pair = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
      const key = (await crypto.subtle.exportKey("jwk", pair.publicKey)).x;
      const policy = parseKeyRules([
        { origin: "prod", key, gidPrefix: "rg-", maxSeconds: 60, providers: p, audience: aud },
      ]);
      const body = JSON.stringify({
        [provider === "openai" ? "max_completion_tokens" : "max_tokens"]: 24,
        messages: [{ content: "OK", role: "user" }],
        model,
        stream: true,
      });
      const ticket = randomBytes(32).toString("base64url"),
        gid = "rg-" + ticket + "." + hash("devkey.reviewed.body.v1\0" + body, "base64url");
      let calls = 0;
      const runtime = new Miniflare(
        convertV4MiniflareOptions({
          modules: [
            { type: "ESModule", path: resolve(root, "build/index.js") },
            { type: "CompiledWasm", path: resolve(root, "build/index_bg.wasm") },
          ],
          modulesRoot: resolve(root, "build"),
          compatibilityDate: "2026-03-01",
          host: "127.0.0.1",
          cf: false,
          bindings: {
            CATALOG_STATE: "scoped-review-chat-" + (provider === "openai" ? "stream" : provider),
            ENVIRONMENT: "demo",
            GATEWAY_HOST: host,
            CHAT_MODEL: model,
            REVIEW_CLEANUP: "expired-only",
            REVIEW_ISSUER_ED25519: key,
            ["REVIEW_STREAM_" + provider.toUpperCase() + "_API_KEY"]: "only_synthetic_secret",
            ...(d1 ? { REVIEW_REVOCATION: "d1-live" } : {}),
          },
          d1Databases: { REVIEW_SPENT: "test" },
          kvNamespaces: d1 ? [] : ["REVOCATIONS"],
          ratelimits: { CHAT_LIMIT: limit("22224"), INGRESS_LIMIT: limit("22225") },
          outboundService: async (req) => {
            calls++;
            assert.equal(req.url, endpoints[provider]);
            assert.equal(req.method, "POST");
            assert.equal(await req.text(), body);
            assert.equal(req.headers.get("authorization"), "Bearer only_synthetic_secret");
            const delta = (content, finish_reason) =>
              "data: " +
              JSON.stringify({ choices: [{ index: 0, delta: { content }, finish_reason }] }) +
              "\n\n";
            return new Response(delta("O", null) + delta("K", "stop") + "data: [DONE]\n\n", {
              headers: { "content-type": "text/event-stream" },
            });
          },
        }),
      );
      try {
        const db = await runtime.getD1Database("REVIEW_SPENT");
        for (const statement of readFileSync(resolve(__dirname, "../edge/review-spent.sql"), "utf8")
          .replace(/^--.*$/gm, "")
          .trim()
          .split(/\n(?=CREATE )/)) {
          await db.prepare(statement).run();
        }
        if (d1)
          await db
            .prepare(
              "INSERT INTO review_control VALUES(1,?1,'demo',?2,?3,lower(hex(randomblob(16))),1,unixepoch(),0)",
            )
            .bind(aud, key, model)
            .run();
        else
          await (
            await runtime.getKVNamespace("REVOCATIONS")
          ).put("revoked", JSON.stringify({ at: Date.now() - 20, revoked: [] }));
        const iat = Math.floor(Date.now() / 1000);
        async function send(changes, status) {
          const token = await signGrantToken(
            { v: 1, env: "demo", gid, aud, iat, exp: iat + 55, p, ...changes },
            pair.privateKey,
          );
          if (status === 200) assert.deepEqual((await verifyGrantToken(token, policy)).p, p);
          const res = await runtime.dispatchFetch(aud, {
            method: "POST",
            headers: { authorization: "Bearer " + token, "content-type": "application/json" },
            body,
          });
          const data = await res.text();
          count++;
          assert.equal(res.status, status);
          if (status === 200) {
            assert(data.includes("[DONE]"));
            accepted++;
          }
          assert(!data.includes("only_synthetic_secret") && !data.includes("sk1."));
        }
        for (const changes of [
          { p: [provider] },
          { p: [...p, "other"] },
          { aud: [aud] },
          { aud: "https://" + host },
          { env: "other" },
          { gid: "cg-" + ticket },
          { exp: iat + 61 },
        ]) {
          await send(changes, 403);
        }
        const spent = async () => (await db.prepare("SELECT count(*) AS n FROM review_spent").first()).n;
        assert.equal(calls, 0);
        assert.equal(await spent(), 0);
        await send({}, 200);
        await send({}, 403);
        assert.equal(calls, 1);
        assert.equal(await spent(), 1);
        console.log(provider, d1 ? "D1" : "KV", "ok");
      } finally {
        await runtime.dispose();
      }
    }
  assert.equal(count, 90);
  assert.equal(accepted, 10);
  console.log(
    "Verified 90 private Worker requests with the pinned ShipKey signer, 10 forwarded once and 80 denied.",
  );
}
run().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});

"""Offline comparison of ShipKey syncTarget on eight synthetic destinations.

Use a trusted checkout with Bun dependencies already installed. No live accounts.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {configuredSecretRefs} from "./src/config.ts";
import {syncTarget} from "./src/commands/sync.ts";
const original = console.log;
console.log = console.error = () => {};
const names = Array.from({length:8}, (_,i) => "worker-" + (i+1));
const mapping = Object.fromEntries(names.map(n => [n,{CF_ALIAS:"KEY_NAME"}]));
const config = {
    project:"demo", vault:"Demo Vault", backend:"1password",
    providers:{"Test Provider":{fields:["KEY_NAME"]}}, targets:{cloudflare:mapping},
};
const ref = configuredSecretRefs(config,"dev");
const rows = [];
for (const fault of ["ok","offline","read","denied","lost"]) {
    const submitted = [], recorded = [];
    let reads=0;
    const backend = {name:"1password", read:async (r) => {
        reads++;
        if (reads===4 && fault==="read") throw Error("fake unavailable");
        return r.field;
    }};
    const target = {
        name:"cloudflare", checkStatus:async () => fault==="offline" ? "missing" : "ready",
        installHint:() => "fake missing",
        sync:async (pairs, dest) => {
            if (pairs.length!==1 || pairs[0].name!=="CF_ALIAS" || pairs[0].value!=="KEY_NAME") {
                throw Error("unexpected selection");
            }
            submitted.push(dest);
            if(dest==="worker-4" && fault==="lost") throw Error("synthetic lost response");
            if(dest==="worker-4" && fault==="denied") return {success:[],failed:[{name:"CF_ALIAS",error:"denied"}]};
            return {success:["CF_ALIAS"],failed:[]};
        },
    };
    const ledger = {record:(key,value,env) => {
        if (value!=="KEY_NAME" || env!=="dev") throw Error("unexpected input");
        recorded.push(key);
    }};
    const failures=await syncTarget(target,mapping,ref,backend,{ledger,project:"demo",target:"cloudflare",env:"dev"});
    rows.push({fault,submitted,reads,failures,recorded:new Set(recorded).size});
}
original(JSON.stringify(rows));
"""

def verify(bun, checkout):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        raw = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", ADAPTER],
                                      cwd=checkout, env=dict(PATH=home, HOME=home),
                                      stdin=subprocess.DEVNULL, timeout=30)
    rows = json.loads(raw)
    all_names = [f"worker-{n}" for n in range(1, 9)]
    for mode, row in zip(["ok","offline","read","denied","lost"], rows, strict=True):
        count = 0 if mode == "offline" else 8
        expected = all_names[:count]
        if mode == "read":
            expected.remove("worker-4")
        success = count-int(mode in ("read", "denied", "lost"))
        assert row == dict(fault=mode, submitted=expected, reads=count, failures=8-success, recorded=success)
        print(f"{mode} attempts={len(expected)} recorded={success} failures={8-success}")

if __name__ == "__main__":
    if not __debug__ or os.geteuid()==0 or len(sys.argv)!=3:
        sys.exit("Run as a regular user with BUN TRUSTED_SHIPKEY_CHECKOUT.")
    verify(*(Path(a).resolve(strict=True) for a in sys.argv[1:]))

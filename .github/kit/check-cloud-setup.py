"""Inspect all five offline plans. --client PATH checks an unpacked release. --install builds the generated Linux script from a local Git fixture."""
import base64
import hashlib
import hmac
import time
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

verify_binary = len(sys.argv) == 3 and sys.argv[1] == "--client"
if not __debug__ or (not verify_binary and sys.argv[1:] not in ([], ["--install"])):
    sys.exit(__doc__)
binary = (Path(sys.argv[2]).resolve() if verify_binary else
          Path(os.environ["CARGO_TARGET_DIR"]).resolve() / "debug/devkey-grant")
root = Path(__file__).resolve().parents[2]
route = dict(site="https://accounts.example.org",
             target=dict(gateway="catalog.example.org", provider="openai", environment="demo",
                         issuer="11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"))
data = json.dumps(route)
owner = base64.urlsafe_b64encode(b"a"*32).decode().rstrip("=")
parts = ["devkey.cloud.catalog.test.v1", route["site"], "https://catalog.example.org/openai/v1/models",
         "demo", route["target"]["issuer"]]
resource = base64.urlsafe_b64encode(hashlib.sha256("\0".join(parts).encode()).digest()).decode().rstrip("=")
with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp).resolve()
    home = work / "home with spaces"
    home.mkdir(mode=0o700)
    env = dict(HOME=str(home), PATH=os.environ["PATH"], GIT_CONFIG_NOSYSTEM="1",
               RUSTUP_HOME=os.environ.get("RUSTUP_HOME", str(Path.home()/".rustup")),
               CARGO_HOME=os.environ.get("CARGO_HOME", str(Path.home()/".cargo")),
               CARGO_NET_OFFLINE="true", SHIPKEY_ENV_KEY="canary", DEVKEY_TOKEN="canary")

    def run(*args, stdin="", fail=False, timeout=20):
        p = subprocess.run(args, env=env, cwd=work, input=stdin, text=True, capture_output=True, timeout=timeout)
        assert "canary" not in p.stdout + p.stderr
        if fail:
            assert p.returncode != 0 and not p.stdout
        else:
            assert p.returncode == 0, (args[0], p.stderr[-500:])
        return p.stdout.strip()

    pin = "1234567890abcdef"*2+"a"*8
    if sys.argv[1:] == ["--install"]:
        assert sys.platform == "linux"
        repo = work / "local source"
        for folder in ["cloud/src", "cloud/routes/src", "deploy/grant/src"]:
            shutil.copytree(root/folder, repo/folder)
        for file in ["cloud/Cargo.toml", "cloud/routes/Cargo.toml", "deploy/grant/Cargo.toml",
                     "deploy/grant/Cargo.lock", "edge/review-spent.sql"]:
            (repo/file).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(root/file, repo/file)
        run("git","init","-q",repo)
        git = ["git","-C",repo]
        run(*git,"add",".")
        run(*git,"-c","user.name=DevKey","-c","user.email=test@example.org","commit","-qm","fixture")
        pin = run(*git,"rev-parse","HEAD")
        # An uncommitted change in the checkout must not be built.
        (repo/"deploy/grant/src/main.rs").write_text('compile_error!("dirty checkout");')
    for platform in ["codex","claude","cursor","copilot","generic"]:
        args = [binary,"cloud-setup","--platform",platform,"--ref",pin]
        plan = json.loads(run(*args,"--json",stdin=data))
        script = run(*args,"--script",stdin=data)
        assert plan["script"].strip() == script
        assert plan["resource"] == resource and plan["ref"] == pin
        assert plan["route"] == route and plan["runtimeHosts"] == ["accounts.example.org","catalog.example.org"]
        assert plan["directory"] == f".devkey-cloud/{pin}-{resource}"
        assert not any(plan[k] for k in ("enrolled","runtimeChecked","renewsWithoutOwner"))
        human = run(*args,stdin=data)
        assert all("check-resume" in s for s in [human, plan["instructions"]])
        assert "check-resume" not in script
        body = plan["steps"][0]["body"]
        assert body in human and "client.key" not in human and owner not in human
        if platform == "cursor":
            assert json.loads(body) == dict(install="bash .cursor/devkey-setup.sh")
        elif platform == "copilot":
            assert "contents: read" in body
            assert "\n".join(line[10:] for line in body.split("run: |\n")[1].splitlines()) == script
        else:
            assert script == body
        run("bash","-n",stdin=script)
    for bad in [data + "{}", data.replace('"demo"', '"$(canary)"'), data.replace('"site"', '"site":"canary","site"'),
                json.dumps(dict(route,owner=owner)), json.dumps(dict(route,secret="canary")), " "*4097+data]:
        run(*args,"--script",stdin=bad,fail=True)
    run(*args[:-1],"main",stdin=data,fail=True)
    run(*args,"--json","--script",stdin=data,fail=True)
    assert not list(home.iterdir())
    print("Verified five cloud setup plans, independent route digest and eight input refusals.")
    # A plan can be copied. Only the independently pinned client may
    # continue across jobs. Never use an actual network or phone here.
    client_dir = work / "first"
    second_dir = work / "second"
    profile_json = json.dumps(dict(route,owner=owner))
    identity = json.loads(run(binary,"init",client_dir,stdin=profile_json))
    other = json.loads(run(binary,"init",second_dir,stdin=profile_json))
    device = identity["device"]
    assert device != other["device"]
    binding = run(binary,"cloud-pin",owner,device,stdin=data)
    fields = ["devkey.cloud.client.v1",resource,owner,device,""]
    assert binding == "dc1-" + base64.urlsafe_b64encode(hashlib.sha256("\0".join(fields).encode()).digest()).decode().rstrip("=")
    prefix = (binary,"cloud-client",client_dir,binding)
    ok = dict(localOnly=True,identityMatched=True,enrollmentChecked=False,permissionChecked=False)
    assert json.loads(run(*prefix,"check")) == ok
    assert json.loads(run(*prefix,"status")) == dict(localOnly=True,state="empty",canWait=False)
    for name in ["init","enroll","join","public","request-text","check-extra","invite"]:
        run(*prefix,name,fail=True)
    run(*prefix,"probe","--gateway-report",fail=True)
    missing = work / "missing"
    for directory,expected in [(missing,binding),(second_dir,binding),(client_dir,""),(client_dir,resource),
                               (client_dir,binding+"x"),(client_dir,"DC1-"+binding[4:])]:
        run(binary,"cloud-client",directory,expected,"check",fail=True)
    assert not missing.exists()
    cfg = client_dir / "client.json"
    key = client_dir / "client.key"
    original = key.read_bytes()
    for changed in [dict(route,owner=other["device"]),
                    dict(route,owner=owner,target=dict(route["target"],environment="new"))]:
        cfg.write_text(json.dumps(changed))
        run(*prefix,"check",fail=True)
    cfg.write_text(profile_json)
    key.write_bytes((second_dir/"client.key").read_bytes())
    run(*prefix,"check",fail=True)
    key.write_bytes(original)
    cfg.chmod(0o644)
    run(*prefix,"check",fail=True)
    cfg.chmod(0o600)
    assert json.loads(run(*prefix,"check")) == ok
    assert sorted(p.name for p in client_dir.iterdir()) == ["client.json","client.key"]
    print("Verified cloud client continuity, identity changes, missing keys and offline-only checks.")
    def check_resume(cmd):
        # Construct a valid journal for this disposable identity independently.
        # check-resume only reports eligibility. review-link can return
        # the public ID and the two domain-separated lookup tags below.
        journal = client_dir / "catalog-request.json"

        def b64(raw):
            return base64.urlsafe_b64encode(raw).decode().rstrip("=")

        def fixture(stage, age=2):
            issued = int(time.time()) - age
            nonce = b64(b"n"*32)

            def mac(domain, suffix=b""):
                fields = [domain, route["site"], owner, device, resource, str(issued), nonce, ""]
                return b64(hmac.digest(original, "\0".join(fields).encode()+suffix, "sha256"))

            pickup = mac("devkey.catalog.pickup.v1")
            ticket = "\0".join(["devkey.cloud.pickup.v1", route["site"], pickup])
            tag = mac("devkey.catalog.record.v1", json.dumps(stage).encode())
            journal.write_text(json.dumps(dict(issued=issued, nonce=nonce, stage=stage, tag=tag)))
            journal.chmod(0o600)
            return "cg-"+b64(hashlib.sha256(ticket.encode()).digest()), issued+180

        run(*cmd, "check-resume", "cg-"+owner, fail=True)
        assert not journal.exists()
        for stage in ["unconfirmed", "submitted", "waiting", "denied", "reading", "read"]:
            gid, deadline = fixture(stage)
            before = journal.read_bytes()
            if stage in ["unconfirmed", "submitted", "waiting"]:
                assert json.loads(run(*cmd, "check-resume", gid)) == dict(
                    ok, requestMatched=True, state=stage, deadline=deadline, canWait=True)
            else:
                run(*cmd, "check-resume", gid, fail=True)
            if stage in ("submitted", "waiting"):
                issued = str(deadline - 180)
                message = "\n".join(["devkey.cloud.catalog.request.v1", route["site"], owner,
                                     device, gid[3:], issued, resource])
                request = b64(hashlib.sha256(("devkey.catalog.lookup.claim.v1\0"+message).encode()).digest())
                fields = ["devkey.catalog.lookup.account.v1", route["site"], owner, gid[3:], issued, request]
                account = b64(hashlib.sha256("\0".join(fields).encode()).digest())
                assert run(*cmd, "review-link", gid) == f"devkey-pair://catalog/v1/{issued}/{gid[3:]}/{request}/{account}"
                run(*cmd, "review-link", gid, "--qr", fail=True)
            else:
                run(*cmd, "review-link", gid, fail=True)
            assert journal.read_bytes() == before
        gid, _ = fixture("submitted", 181)
        run(*cmd, "check-resume", gid, fail=True)
        run(*cmd, "review-link", gid, fail=True)
        gid, _ = fixture("submitted")
        for tail in [[], [gid[3:]], [gid+"x"], ["cg-"+owner], [gid, "--gateway-report"]]:
            run(*cmd, "check-resume", *tail, fail=True)
            run(*cmd, "review-link", *tail, fail=True)
        for malformed in ["{}", journal.read_text().replace("submitted", "waiting")]:
            journal.write_text(malformed)
            for tail in [("check",), ("check-resume", gid), ("review-link", gid), ("status",), ("mcp",)]:
                run(*cmd, *tail, fail=True)
            assert journal.read_text() == malformed
        journal.unlink()

    check_resume(prefix)
    keys = work / "private key volume"
    keys.mkdir(mode=0o700)
    mounted = (*prefix, "--key-dir", keys)
    single = keys / "client.key"
    link = work / "key alias"
    link.symlink_to(keys)
    run(*mounted, "check", fail=True)
    key.rename(single)
    try:
        run(*prefix, "check", fail=True)
        run(*mounted, "check", fail=True)
        keys.chmod(0o500)
        run(*mounted, "check", fail=True)
        single.chmod(0o400)
        for _ in range(2):
            assert json.loads(run(*mounted, "check")) == ok
            assert json.loads(run(*mounted, "status"))["state"] == "empty"
        check_resume(mounted)
        for path in [link, keys.name, client_dir, missing, str(keys)+"/../"+keys.name]:
            run(*prefix, "--key-dir", path, "check", fail=True)
        for tail in [[], ["--key-dir", keys, "check"], ["mcp","--key-dir",keys], ["init"]]:
            run(*mounted, *tail, fail=True)
        run(*prefix, "--key-dir", fail=True)
        run(binary, "cloud-client",client_dir,binding+"x","--key-dir",keys,"check",fail=True)
        key.symlink_to(missing)
        run(*mounted, "check", fail=True)
        key.unlink()
        os.link(single, work/"hardlink")
        run(*mounted, "check", fail=True)
        (work/"hardlink").unlink()
        key.write_bytes(original)
        key.chmod(0o600)
        run(*mounted, "check", fail=True)
        key.unlink()
        journal = client_dir / "catalog-request.json"
        journal.write_text("{}")
        journal.chmod(0o600)
        run(*mounted, "check", fail=True)
        run(*mounted, "mcp", fail=True)
        assert journal.read_text() == "{}"
        journal.unlink()
        keys.chmod(0o700)
        run(*mounted, "check", fail=True)
        extra = keys/"client.json"
        extra.write_text(profile_json)
        keys.chmod(0o500)
        run(*mounted, "check", fail=True)
        keys.chmod(0o700)
        extra.unlink()
        single.rename(work/"held")
        single.symlink_to(work/"held")
        keys.chmod(0o500)
        run(*mounted, "check", fail=True)
        keys.chmod(0o700)
        single.unlink()
        (work/"held").rename(single)
        keys.chmod(0o500)
        for bad in [(second_dir/"client.key").read_bytes(),original[:-1],original+b"x"]:
            single.chmod(0o600)
            single.write_bytes(bad)
            single.chmod(0o400)
            run(*mounted, "check", fail=True)
    finally:
        keys.chmod(0o700)
    # Restore the synthetic identity used by the independent installer checks.
    # A split client must work with the new binary, and the original layout
    # must still work after removing the mount.
    single.chmod(0o600)
    single.write_bytes(original)
    single.rename(key)
    assert json.loads(run(*prefix, "check")) == ok
    print("Verified offline resume checks for six stages in both device-key layouts.")
    print("Verified separate private key directory, fail-closed key selection and journal validation.")
    if sys.argv[1:] == ["--install"]:
        setup = work/"setup.sh"
        setup.write_text(script+"\n")
        base = home/".devkey-cloud"
        other = work/"other"
        other.mkdir()
        base.symlink_to(other)
        run("bash",setup,"--offline",repo,fail=True)
        assert not list(other.iterdir())
        base.unlink()
        run("bash",setup,"--offline","relative",fail=True)
        run("bash","-s","--","--offline",repo,stdin=script.replace(pin,"a"*40),fail=True)
        assert not list(base.iterdir())
        stage = base/f".build-{pin}-{resource}"
        stage.mkdir()
        (stage/"keep").write_text("preexisting")
        run("bash",setup,"--offline",repo,fail=True)
        assert (stage/"keep").read_text() == "preexisting"
        stage.rename(work/"interrupted")
        assert "No device enrolled." in run("bash",setup,"--offline",repo,timeout=540)
        slot = home/plan["directory"]
        assert list(base.iterdir()) == [slot]
        assert sorted(p.name for p in slot.iterdir()) == ["devkey-grant","route.json"]
        assert [p.stat().st_mode & 0o777 for p in [slot,slot/"devkey-grant",slot/"route.json"]] == [0o700,0o700,0o600]
        assert run("bash","-ec",plan["steps"][1]["body"]) == resource
        client = slot/"devkey-grant"
        public = (slot/"route.json").read_text()
        assert json.loads(public) == route
        assert json.loads(run(client,*prefix[1:],"check")) == ok
        key.rename(single)
        single.chmod(0o400)
        keys.chmod(0o500)
        try:
            assert json.loads(run(client,*mounted[1:],"check")) == ok
            run(client,*prefix[1:],"check",fail=True)
        finally:
            keys.chmod(0o700)
        profile = run(client,"cloud-profile",owner,stdin=public)
        assert json.loads(profile) == dict(route,owner=owner)
        assert json.loads(run(client,"inspect",stdin=profile))["resource"] == resource
        assert not list(home.rglob("client.key"))
        before = [(p.stat().st_ino,p.read_bytes()) for p in (client,slot/"route.json")]
        assert "No device enrolled." in run("bash",setup,"--offline",repo,timeout=540)
        assert before == [(p.stat().st_ino,p.read_bytes()) for p in (client,slot/"route.json")]
        assert str(home).encode() not in client.read_bytes()
        (slot/"route.json").write_text("conflict")
        run("bash",setup,"--offline",repo,fail=True)
        assert (slot/"route.json").read_text() == "conflict"
        assert list(base.iterdir()) == [slot]
        print("Verified pinned offline Linux installation, identical rebuild, conflict refusal and manual client profile.")

"""Offline reference and direnv check in temporary projects, including temporary trust state.
Usage: python3 -I checks/envrc.py /absolute/path/to/devkey /absolute/path/to/direnv
Use independently verified binaries. No login, external account, real secrets or existing project.
"""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

if not __debug__ or len(sys.argv) != 3 or os.geteuid() == 0:
    sys.exit(__doc__)
helper, direnv = [Path(p).resolve(strict=True) for p in sys.argv[1:]]


def test(stage):
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp).resolve()
        project = home/"work space"
        project.mkdir(mode=0o700)
        env = dict(HOME=str(home), PATH="/usr/bin:/bin", XDG_CONFIG_HOME=str(home/"config"),
                   XDG_CACHE_HOME=str(home/"cache"), XDG_DATA_HOME=str(home/"data"),
                   XDG_STATE_HOME=str(home/"state"), DIRENV_CONFIG=str(home/"config/direnv"),
                   SHELL="/bin/bash")
        fields = ["DEMO_API_KEY", "DEMO_SECOND", "DEMO_IGNORED"]
        selected = fields[:2]
        config = dict(project="demo", vault="Demo Vault",
                      providers={"Sample (API)": dict(fields=fields)})
        (project/"shipkey.json").write_text(json.dumps(config))
        inventory = [dict(vault="Demo Vault", project="demo", provider="Sample API",
                          field=k, env=stage) for k in fields]
        expected = {k: f"op://Demo Vault/Sample API/demo-{stage}/{k}" for k in selected}
        rc = project/".envrc"

        def command(*args, data=None, ok=True):
            result = subprocess.run(args, cwd=project, env=env, text=True, capture_output=True,
                                    input=json.dumps(data) if data is not None else "", timeout=15)
            assert (result.returncode == 0) == ok, (args[0].name, args[1], result.returncode)
            if args[0] == helper:
                assert all(s not in result.stderr + result.stdout for s in ("DEMO_", "op://", "Demo Vault"))
                if not ok:
                    assert not result.stdout
            return result.stdout

        def vault(mode, *args, data=None, ok=True):
            out = command(helper, "vault", "envrc-"+mode, stage, *args, data=data, ok=ok)
            if ok:
                report = json.loads(out)
                assert report["referencesOnly"] and report["fields"] == 2
                assert not report["vaultAccessed"] and not report["direnvInvoked"]
                assert report["inventoryChecked"] == report["vaultNameCompared"] == (mode != "check")
                return report

        vault("plan", *selected, data=inventory[:-1], ok=False)
        report = vault("plan", *selected, data=inventory)
        assert not rc.exists()
        pin = report["sha256"]
        vault("create", "0"*64, *selected, data=inventory, ok=False)
        assert not rc.exists()
        assert vault("create", pin, *selected[::-1], data=inventory)["created"]
        assert vault("check", *selected)["checked"]
        assert stat.S_IMODE(rc.stat().st_mode) == 0o600
        assert hashlib.sha256(rc.read_bytes()).hexdigest() == pin
        # Never ask direnv to approve bytes other than the complete known fixture.
        safe = "# DevKey references only. Review before direnv allow.\n"
        safe += "".join(f"export {k}='{v}'\n" for k,v in sorted(expected.items()))
        assert rc.read_bytes() == safe.encode()

        def blocked():
            out = command(direnv, "export", "json", ok=False)
            assert all(key not in out for key in fields)

        blocked()
        command(direnv, "allow", ".")
        loaded = json.loads(command(direnv, "export", "json"))
        assert {k:v for k,v in loaded.items() if k.startswith("DEMO_")} == expected
        rc.write_text(safe + "# changed\n")
        vault("check", *selected, ok=False)
        blocked()
        rc.write_text(safe)
        command(direnv, "deny", ".")
        # Explicitly denied files may be silently skipped with success.
        denied = command(direnv, "export", "json")
        assert all(key not in denied for key in fields)
        assert vault("check", *selected)["sha256"] == pin
        assert {p.name for p in project.iterdir()} == {".envrc","shipkey.json"}


for stage in ["dev","test_2","prod"]:
    test(stage)
print("Verified selected references, approval, changed-file blocking and denial in three isolated direnv projects.")

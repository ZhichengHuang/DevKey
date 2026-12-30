"""Reject each partial terminal, then check Mac-only dispatch with invalid IDs."""
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile


def verify(helper, project):
    sample = b'{"project":"demo","vault":"Demo Vault","providers":{"Test":{"fields":["KEY_NAME"]}}}'
    config = project / "shipkey.json"
    config.write_bytes(sample)
    # Always invalid: the all-terminal case must stop before client discovery.
    migration = ("op-reference", "op-undo-reference")
    multi = tuple(name + "-batch" for name in migration)
    many = tuple(name + "-many" for name in migration)
    fields = ("op-add-field", "op-update-field")
    rotations = ("start-rotation", "record-rotation")
    bw_create = ("bw-create", "bw-recover")
    bw_fields = ("bw-create-fields", "bw-verify-create")
    bw_edit = ("bw-add-field", "bw-update-field", "bw-verify-edit")
    bw_batch = ("bw-push", "bw-verify-push")
    op_batch = ("op-push", "op-verify-push")
    op_new = ("op-create-many", "op-verify-create")
    mixed = ("op-push-mixed", "op-verify-mixed")
    op_many = ("op-push-many", "op-verify-many")
    bw_many = ("bw-push-many", "bw-verify-many")
    for action in (*mixed, *op_new, *op_many, *bw_many, *bw_batch, *op_batch, "op-ledger-many", "op-ledger-status", "bw-ledger-status", *bw_create, *bw_fields, *bw_edit, *rotations, "sync-run-review", "sync-run-status", "sync-run", "sync-worker", "sync-github", "sync-worker-record", "sync-github-record", "op-list", "op-list-details", "op-check", "op-create", "op-replace", *migration, *multi, *many, *fields):
        batch_reference = action in multi
        if batch_reference:
            action = action.removesuffix("-batch")
        extra = ["invalid"] if action in ("op-replace", "op-ledger-status") else []
        if action in bw_create or action in bw_edit:
            extra = ["invalid"] * (2 if action in bw_edit else 1)
        if action in fields:
            extra = ["invalid", "--preserve", "staging"]
        if action in migration:
            extra = ["invalid", str(project)]
            if batch_reference:
                extra.extend(["--also", "PEER"])
        source = [".env.dev"] if action in migration else []
        args = [action, "dev", "KEY_NAME", *source, "invalid", "invalid", *extra]
        if action in many:
            args = [action, "dev", ".env.dev", "invalid", "invalid", str(project),
                    "--item", "invalid", "KEY_NAME", "--item", "invalid", "PEER"]
        if action == "op-ledger-many":
            args = [action, "dev", "invalid", "invalid", "--item", "ONE", "invalid", "--item", "TWO", "invalid"]
        if action in mixed:
            args = [action, "dev", ".env.dev", "invalid", "invalid",
                    "--create", "ONE", "--item", "invalid", "update:TWO"]
        if action in op_new:
            args = [action, "dev", ".env.dev", "invalid", "invalid", "KEY_NAME"]
        if action in op_many:
            args = [action, "dev", ".env.dev", "invalid", "invalid",
                    "--item", "invalid", "add:ONE", "--item", "invalid", "update:TWO"]
        if action in bw_fields:
            args = [action, "dev", ".env.dev", "invalid", "invalid", "invalid", "KEY_NAME"]
        if action in bw_many:
            args = [action, "dev", ".env.dev", "invalid", "invalid", "invalid",
                    "--item", "invalid", "add:ONE", "--item", "invalid", "update:TWO"]
        if action in bw_batch or action in op_batch:
            args = [action, "dev", ".env.dev", "invalid", "invalid", "invalid", "invalid", "add:ONE", "update:TWO"]
        if action == "bw-ledger-status":
            args = [action, "dev", "invalid", "invalid", "invalid"]
        if action in rotations:
            ids = ["invalid"] * (1 if action == "start-rotation" else 2)
            args = ["sync-run", action, *ids, "dev", "KEY_NAME", "invalid", "invalid", "invalid"]
        if action == "sync-run":
            args = [action, "start", "dev", "KEY_NAME", "invalid", "invalid", "invalid"]
        if action == "sync-run-review":
            args = ["sync-run", "review", "invalid", "dev", "KEY_NAME", "invalid", "invalid", "invalid"]
        if action == "sync-run-status":
            args = ["sync-run", "status", "../invalid"]
        record = action in ("sync-worker-record", "sync-github-record")
        if record:
            action = action.removesuffix("-record")
        if action == "sync-worker":
            args = [action, "check", "dev", "demo-worker", "invalid", "invalid",
                    "ALIAS", "KEY_NAME", "invalid", "invalid", "invalid"]
        if action == "sync-github":
            args = [action, "check", "dev", "owner/repository", "42", "ALIAS", "KEY_NAME",
                    "invalid", "invalid", "invalid", "invalid"]
        if record:
            args[1:2] = ["--record", "create"]
        if action in ("op-list", "op-list-details"):
            args = ["op-list", "dev", "invalid", "invalid"]
            if action == "op-list-details":
                args.append("--show-items")
        for mask in range(8):
            master, slave = pty.openpty()
            try:
                result = subprocess.run(
                    [helper, "vault", *args],
                    stdin=slave if mask & 1 else subprocess.DEVNULL,
                    stdout=slave if mask & 2 else subprocess.PIPE,
                    stderr=slave if mask & 4 else subprocess.PIPE,
                    cwd=project, env={"HOME": str(project)}, timeout=10,
                )
                assert result.returncode > 0 and not result.stdout
                if mask & 4:
                    assert select.select([master], [], [], 2)[0]
                    os.set_blocking(master, False)
                    output = os.read(master, 4096)
                else:
                    output = result.stderr
                if mask != 7:
                    assert b"interactive macOS terminal" in output
                elif action in op_new:
                    if sys.platform == "darwin":
                        assert b"1Password batch creation stopped" in output
                    else:
                        assert b"macOS" in output
                elif action in mixed:
                    if sys.platform == "darwin":
                        assert b"1Password mixed operation stopped" in output
                    else:
                        assert b"macOS" in output
                elif action in op_many:
                    if sys.platform == "darwin":
                        assert b"1Password multi-item operation stopped" in output
                    else:
                        assert b"macOS" in output
                elif action in bw_fields:
                    if sys.platform == "darwin":
                        assert b"Bitwarden creation stopped" in output or b"Bitwarden creation is unconfirmed" in output
                    else:
                        assert b"macOS" in output
                elif action in bw_many:
                    if sys.platform == "darwin":
                        assert b"Bitwarden multi-note operation stopped" in output
                    else:
                        assert b"macOS" in output
                elif action in op_batch:
                    if sys.platform == "darwin":
                        assert b"1Password batch stopped" in output
                    else:
                        assert b"macOS" in output
                elif action in bw_batch:
                    if sys.platform == "darwin":
                        assert b"Bitwarden batch stopped" in output or b"Edit not confirmed" in output
                    else:
                        assert b"macOS" in output
                elif action == "bw-ledger-status":
                    assert b"Bitwarden ledger comparison stopped" in output
                elif action in bw_create or action in bw_edit:
                    if sys.platform == "darwin":
                        assert b"Bitwarden stopped before" in output
                    else:
                        assert b"macOS" in output
                elif sys.platform == "darwin" and action in rotations:
                    assert b"Check vault rotation progress" in output
                elif sys.platform == "darwin" and action.startswith("sync-run"):
                    assert b"Check vault sync-run status" in output
                elif sys.platform == "darwin" and action == "sync-worker":
                    assert b"Worker sync stopped before submission" in output
                elif sys.platform == "darwin" and action == "sync-github":
                    assert b"GitHub sync stopped before submission" in output
                elif sys.platform == "darwin" and action in fields:
                    assert b"Field change stopped before submission" in output
                elif sys.platform == "darwin" and action in (*migration, *many):
                    assert b"Reference migration stopped" in output
                elif sys.platform == "darwin" and action in ("op-ledger-status", "op-ledger-many"):
                    assert b"1Password ledger comparison stopped" in output
                elif sys.platform == "darwin" and action == "op-replace":
                    assert b"Replacement stopped before submission" in output
                elif sys.platform == "darwin":
                    assert b"Check the active 1Password configuration" in output
                else:
                    assert b"Requires macOS" in output
                assert b"KEY_NAME" not in output and b"Demo Vault" not in output
                assert list(project.iterdir()) == [config] and config.read_bytes() == sample
            finally:
                os.close(slave)
                os.close(master)


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user: python3 -I checks/op-terminal.py HELPER")
    with tempfile.TemporaryDirectory() as folder:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Verified 14 partial terminal refusals and two invalid scopes for direct sync receipts.")
    print("Verified 14 partial terminal refusals and two invalid scopes for op-list.")
    print("Verified 21 partial terminal refusals and three invalid-scope refusals without an account.")
    print("Verified 14 partial terminal refusals and two invalid-scope refusals for reference migration.")
    print("Verified 14 partial terminal refusals and two invalid scopes for multi-field references.")
    print("Verified 14 partial terminal refusals and two invalid scopes for multi-item references.")
    print("Verified 14 partial terminal refusals and two invalid-scope refusals for multi-field edits.")
    print("Verified seven partial terminal refusals and one invalid scope for GitHub sync.")
    print("Verified seven partial terminal refusals and one invalid scope for Worker sync.")
    print("Verified seven partial terminal refusals and one invalid scope for sync-run.")
    print("Verified 14 partial terminal refusals and two invalid scopes for sync-run review and status.")
    print("Verified 14 partial terminal refusals and two invalid scopes for linked rotation.")
    print("Verified 35 partial terminal refusals and five invalid scopes for Bitwarden writes and recovery.")
    print("Verified seven partial terminal refusals and one invalid scope for Bitwarden ledger review.")
    print("Verified 14 partial terminal refusals and two invalid scopes for Bitwarden file creation.")
    print("Verified 14 partial terminal refusals and two invalid scopes for Bitwarden batch push and verification.")
    print("Verified 14 partial terminal refusals and two invalid scopes for multi-note Bitwarden operations.")
    print("Verified seven partial terminal refusals and one invalid scope for 1Password ledger comparisons.")
    print("Verified 14 partial terminal refusals and two invalid scopes for 1Password batches.")
    print("Verified 14 partial terminal refusals and two invalid scopes for 1Password multi-item operations.")
    print("Verified seven partial terminal refusals and one invalid scope for multi-item 1Password ledger comparisons.")
    print("Verified 14 partial terminal refusals and two invalid scopes for 1Password batch creation.")
    print("Verified 14 partial terminal refusals and two invalid scopes for mixed 1Password operations.")

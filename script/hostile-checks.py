#!/usr/bin/env python3
"""Wave 6.5 L4 hostile data-safety checks (zero data loss budget).

Drives the real `mindvault` CLI (which shares the app's atomic save,
vault scan/index and state loading) against hostile vaults:

  1. symlink loop in the vault      -> list/search return, no hang
  2. unicode/RTL/emoji names+body   -> create/capture round-trip exact
  3. corrupted .mindvault/state.json-> CLI still works, notes intact
  4. read-only vault                -> capture fails, original intact
  5. disk-full (1 MiB tmpfs)        -> capture fails, original intact,
                                       no temp litter (needs unshare)
  6. kill -9 during capture loop    -> note is always old-or-new whole,
                                       never torn; temp litter, if any,
                                       is a hidden .mindvault-tmp-*
  7. huge sparse binary attachment  -> list/search return promptly
  8. external churn storm           -> vault hash before == after the
                                       churn settles (nothing the CLI
                                       reads may rewrite notes)
  9. future-dated snapshot files    -> list/search unaffected

Usage: hostile-checks.py [--bin PATH] [--keep]
  --bin defaults to $MINDVAULT_BIN or `mindvault` on PATH.
Exit code 0 = all checks passed (skips are reported, not failures).
"""

import argparse
import hashlib
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

RESULTS = []


def report(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    mark = "PASS" if ok else "FAIL"
    print(f"[{mark}] {name}" + (f" — {detail}" if detail else ""))


def skip(name, detail):
    RESULTS.append((name, None, detail))
    print(f"[SKIP] {name} — {detail}")


def run_cli(binary, vault, *args, stdin=None, timeout=30):
    return subprocess.run(
        [binary, *args, "--vault", str(vault)],
        input=stdin,
        capture_output=True,
        text=True,
        timeout=timeout,
    )


def vault_hash(vault: Path) -> str:
    """Hash of every regular file's relative path + contents, skipping
    symlinks (a loop must not be followed) and .mindvault state."""
    digest = hashlib.sha256()
    for root, dirs, files in os.walk(vault, followlinks=False):
        dirs[:] = [d for d in dirs if d != ".mindvault"
                   and not os.path.islink(os.path.join(root, d))]
        for name in sorted(files):
            path = Path(root) / name
            if path.is_symlink():
                continue
            digest.update(str(path.relative_to(vault)).encode())
            digest.update(path.read_bytes())
    return digest.hexdigest()


def make_vault(base: Path, name: str) -> Path:
    vault = base / name
    vault.mkdir(parents=True)
    return vault


def check_symlink_loop(binary, base):
    vault = make_vault(base, "loop")
    (vault / "Real.md").write_text("# Real\n\nneedle\n", encoding="utf-8")
    (vault / "sub").mkdir()
    os.symlink(vault, vault / "sub" / "loop")
    os.symlink(vault / "self", vault / "self")
    os.symlink(vault / "Real.md", vault / "Link.md")
    try:
        listed = run_cli(binary, vault, "list", timeout=20)
        found = run_cli(binary, vault, "search", "needle", timeout=20)
    except subprocess.TimeoutExpired:
        report("symlink loop", False, "CLI hung")
        return
    ok = (listed.returncode == 0 and "Real.md" in listed.stdout
          and found.returncode == 0 and "Real.md" in found.stdout)
    report("symlink loop", ok,
           f"list={listed.stdout.splitlines()} search rc={found.returncode}")


def check_unicode(binary, base):
    vault = make_vault(base, "unicode")
    title = "ملاحظات שלום 👨\u200d👩\u200d👧 e\u0301"
    body = "# مرحبا\n\nשלום 😀 \u202ertl-override\n"
    created = run_cli(binary, vault, "create", title, "--content", body)
    note = vault / f"{title}.md"
    ok = created.returncode == 0 and note.exists()
    if ok:
        ok = body.strip() in note.read_text(encoding="utf-8")
    captured = run_cli(binary, vault, "capture", "سطر جديد 🎉",
                       "--note", title)
    ok = ok and captured.returncode == 0 \
        and "سطر جديد 🎉" in note.read_text(encoding="utf-8")
    report("unicode/RTL/emoji round-trip", ok,
           f"create rc={created.returncode} capture rc={captured.returncode}")


def check_corrupt_state(binary, base):
    vault = make_vault(base, "corrupt")
    (vault / "Note.md").write_text("# Note\n\nprecious\n", encoding="utf-8")
    state_dir = vault / ".mindvault"
    state_dir.mkdir()
    (state_dir / "state.json").write_bytes(b"{not json\x00\xff")
    before = vault_hash(vault)
    listed = run_cli(binary, vault, "list")
    ok = listed.returncode == 0 and "Note.md" in listed.stdout \
        and vault_hash(vault) == before
    report("corrupted state.json", ok, f"list rc={listed.returncode}")


def check_read_only(binary, base):
    if os.geteuid() == 0:
        # Root ignores mode bits; use a read-only tmpfs mount instead.
        if shutil.which("unshare") is None:
            skip("read-only vault", "running as root and no unshare")
            return
        mount_point = base / "ro-vault"
        mount_point.mkdir()
        inner = r"""
import os, subprocess, sys
vault, binary = sys.argv[1], sys.argv[2]
note = os.path.join(vault, "Note.md")
with open(note, "w") as fh: fh.write("# Note\n\noriginal\n")
subprocess.run(["mount", "-o", "remount,ro,bind", vault], check=True)
proc = subprocess.run([binary, "capture", "should not land",
                       "--note", "Note", "--vault", vault],
                      capture_output=True, text=True)
after = open(note).read()
print("rc", proc.returncode)
print("intact", after == "# Note\n\noriginal\n")
print("err", proc.stderr.strip()[:120])
"""
        script = base / "readonly-inner.py"
        script.write_text(inner, encoding="utf-8")
        cmd = (f"mount -t tmpfs tmpfs {mount_point} && "
               f"exec {sys.executable} {script} {mount_point} {binary}")
        try:
            result = subprocess.run(["unshare", "-rm", "sh", "-c", cmd],
                                    capture_output=True, text=True,
                                    timeout=60)
        except subprocess.TimeoutExpired:
            report("read-only vault", False, "timed out")
            return
        out = result.stdout
        if "intact" not in out:
            skip("read-only vault",
                 f"ro mount unavailable: {result.stderr.strip()[:100]}")
            return
        ok = "intact True" in out and "rc 0" not in out
        report("read-only vault (ro mount)", ok,
               out.replace("\n", "; ")[:160])
        return
    vault = make_vault(base, "readonly")
    note = vault / "Note.md"
    note.write_text("# Note\n\noriginal\n", encoding="utf-8")
    for root, dirs, files in os.walk(vault):
        for name in files:
            os.chmod(Path(root) / name, 0o444)
        os.chmod(root, 0o555)
    try:
        result = run_cli(binary, vault, "capture", "should not land",
                         "--note", "Note")
    finally:
        os.chmod(vault, 0o755)
        os.chmod(note, 0o644)
    ok = result.returncode != 0 \
        and note.read_text(encoding="utf-8") == "# Note\n\noriginal\n" \
        and not list(vault.glob(".mindvault-tmp-*"))
    report("read-only vault", ok,
           f"capture rc={result.returncode} err={result.stderr.strip()[:80]}")


def check_disk_full(binary, base):
    if shutil.which("unshare") is None:
        skip("disk-full save", "unshare not available")
        return
    mount_point = base / "tiny"
    mount_point.mkdir()
    # Inside a user+mount namespace: 1 MiB tmpfs vault, note pre-filled
    # to ~600 KiB, then a capture that cannot fit. The atomic save
    # must fail and leave the original byte-identical.
    inner = r"""
import os, subprocess, sys
vault = sys.argv[1]; binary = sys.argv[2]
os.makedirs(vault, exist_ok=True)
note = os.path.join(vault, "Note.md")
original = "# Note\n\n" + ("x" * 600_000) + "\n"
with open(note, "w") as fh: fh.write(original)
big = "y" * 600_000
proc = subprocess.run([binary, "capture", "-", "--note", "Note",
                       "--vault", vault],
                      input=big, capture_output=True, text=True)
after = open(note).read()
litter = [n for n in os.listdir(vault) if "mindvault-tmp" in n]
print("rc", proc.returncode)
print("intact", after == original)
print("litter", litter)
print("err", proc.stderr.strip()[:120])
"""
    script = base / "diskfull-inner.py"
    script.write_text(inner, encoding="utf-8")
    cmd = (f"mount -t tmpfs -o size=1M tmpfs {mount_point} && "
           f"exec {sys.executable} {script} {mount_point}/vault {binary}")
    try:
        result = subprocess.run(["unshare", "-rm", "sh", "-c", cmd],
                                capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        report("disk-full save", False, "timed out")
        return
    out = result.stdout
    if result.returncode != 0 and "rc" not in out:
        skip("disk-full save",
             f"tmpfs mount unavailable: {result.stderr.strip()[:100]}")
        return
    ok = "intact True" in out and "litter []" in out \
        and "rc 0" not in out
    report("disk-full save", ok, out.replace("\n", "; ")[:160])


def check_kill9(binary, base):
    vault = make_vault(base, "kill9")
    note = vault / "Note.md"
    note.write_text("# Note\n", encoding="utf-8")
    # Each capture appends one whole block ending in an END marker.
    # After a kill -9 at a random moment the file must be a sequence
    # of complete blocks only (atomic rename: old or new, never torn).
    rng = random.Random(20261221)
    torn = None
    for round_no in range(12):
        block = f"BLOCK {round_no}\n" + ("z" * 2_000_000) + f"\nEND {round_no}\n"
        proc = subprocess.Popen(
            [binary, "capture", "-", "--note", "Note", "--vault", str(vault)],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, text=True)
        try:
            proc.stdin.write(block)
            proc.stdin.close()
        except BrokenPipeError:
            pass
        time.sleep(rng.uniform(0, 0.05))
        if proc.poll() is None:
            proc.send_signal(signal.SIGKILL)
        proc.wait()
        text = note.read_text(encoding="utf-8", errors="strict")
        # Every BLOCK must be followed by its END with the full filler.
        for part in text.split("BLOCK ")[1:]:
            head, _, rest = part.partition("\n")
            filler, sep, _ = rest.partition("\nEND ")
            if not sep or len(filler) != 2_000_000 or set(filler) != {"z"}:
                torn = f"round {round_no} block {head} torn"
                break
        if torn:
            break
    litter = [p.name for p in vault.glob("*mindvault-tmp*")
              if not p.name.startswith(".")]
    report("kill -9 during save", torn is None and not litter,
           torn or f"note intact after 12 kills, "
                   f"{len(list(vault.glob('.mindvault-tmp-*')))} hidden temp(s)")


def check_huge_attachment(binary, base):
    vault = make_vault(base, "huge")
    (vault / "Note.md").write_text("# Note\n\nneedle\n", encoding="utf-8")
    big = vault / "disk-image.bin"
    with open(big, "wb") as fh:
        fh.truncate(2 * 1024 * 1024 * 1024)  # sparse 2 GiB
    huge_note = vault / "Huge.md"
    with open(huge_note, "wb") as fh:
        fh.write(b"# Huge\n\nneedle\n")
        fh.truncate(256 * 1024 * 1024)  # sparse 256 MiB .md
    started = time.monotonic()
    try:
        found = run_cli(binary, vault, "search", "needle", timeout=30)
    except subprocess.TimeoutExpired:
        report("huge binary attachment + huge .md", False, "search hung")
        return
    elapsed = time.monotonic() - started
    ok = found.returncode == 0 and "Note.md" in found.stdout
    report("huge binary attachment + huge .md", ok,
           f"search {elapsed:.1f}s rc={found.returncode}")


def check_churn_storm(binary, base):
    vault = make_vault(base, "storm")
    for i in range(50):
        (vault / f"note-{i}.md").write_text(f"# Note {i}\n\nbody {i}\n",
                                            encoding="utf-8")
    # External churn: 1000 rewrites across the vault (sync-client
    # style), then the CLI reads. Reading must not rewrite anything:
    # hash after churn == hash after CLI list+search.
    rng = random.Random(7)
    for round_no in range(1000):
        i = rng.randrange(50)
        (vault / f"note-{i}.md").write_text(
            f"# Note {i}\n\nbody {i} round {round_no}\n", encoding="utf-8")
    before = vault_hash(vault)
    listed = run_cli(binary, vault, "list", timeout=30)
    found = run_cli(binary, vault, "search", "body", timeout=30)
    after = vault_hash(vault)
    ok = listed.returncode == 0 and found.returncode == 0 and before == after
    report("external churn storm integrity", ok,
           f"hash {'stable' if before == after else 'CHANGED'}")


def check_clock_skew(binary, base):
    vault = make_vault(base, "skew")
    (vault / "Note.md").write_text("# Note\n\nneedle\n", encoding="utf-8")
    snaps = vault / ".mindvault" / "snapshots" / "Note"
    snaps.mkdir(parents=True)
    future_ms = int(time.time() * 1000) + 365 * 24 * 3600 * 1000
    (snaps / f"{future_ms:013}-0123456789abcdef-save.md").write_text(
        "from the future\n", encoding="utf-8")
    future = time.time() + 365 * 24 * 3600
    os.utime(vault / "Note.md", (future, future))
    listed = run_cli(binary, vault, "list")
    ok = listed.returncode == 0 and "Note.md" in listed.stdout
    report("clock skew (future snapshot + mtime)", ok,
           f"list rc={listed.returncode}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", default=os.environ.get("MINDVAULT_BIN",
                                                        "mindvault"))
    parser.add_argument("--keep", action="store_true",
                        help="keep the scratch vaults for inspection")
    args = parser.parse_args()
    binary = shutil.which(args.bin) or args.bin
    if not Path(binary).exists():
        print(f"mindvault binary not found: {args.bin}", file=sys.stderr)
        return 2
    binary = str(Path(binary).resolve())

    base = Path(tempfile.mkdtemp(prefix="mindvault-hostile-"))
    print(f"scratch: {base}  binary: {binary}")
    try:
        check_symlink_loop(binary, base)
        check_unicode(binary, base)
        check_corrupt_state(binary, base)
        check_read_only(binary, base)
        check_disk_full(binary, base)
        check_kill9(binary, base)
        check_huge_attachment(binary, base)
        check_churn_storm(binary, base)
        check_clock_skew(binary, base)
    finally:
        if args.keep:
            print(f"kept scratch at {base}")
        else:
            # Read-only check may have left modes behind on failure.
            subprocess.run(["chmod", "-R", "u+w", str(base)],
                           capture_output=True)
            shutil.rmtree(base, ignore_errors=True)
    failed = [name for name, ok, _ in RESULTS if ok is False]
    skipped = [name for name, ok, _ in RESULTS if ok is None]
    print(f"\n{len(RESULTS) - len(failed) - len(skipped)} passed, "
          f"{len(failed)} failed, {len(skipped)} skipped")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

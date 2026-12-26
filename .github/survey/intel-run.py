# Runs the Intel programs and compares their results with the fixture expectations.
import json, os, pathlib, subprocess, sys
root = pathlib.Path(sys.argv[1]); bad = ran = 0
for path in sorted(root.iterdir()):
    if path.suffix == ".json": continue
    path.chmod(0o755); ran += 1
    side = path.with_name(path.name + ".json")
    want = json.loads(side.read_text()) if side.exists() else {}
    try:
        r = subprocess.run([str(path.resolve())], capture_output=True, timeout=60)
        code, out, err = r.returncode, r.stdout, r.stderr
    except subprocess.TimeoutExpired as e:
        code, out, err = "timeout", e.stdout or b"", e.stderr or b""
    expected = next((want[k] for k in ("exit_code", "exit", "status") if k in want), 0)
    ok = code == expected
    bad += not ok
    print("ok  " if ok else "DIFF", path.name, code, expected, "" if ok else (want, out[-300:], err[-600:]))
print("ran", ran, "different", bad); sys.exit(bad != 0)

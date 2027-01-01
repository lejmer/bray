import collections, subprocess, sys, threading, time

program, workers, minutes = sys.argv[1], int(sys.argv[2]), float(sys.argv[3])
end = time.time() + minutes * 60
lock = threading.Lock()
results = collections.Counter()
slowest = 0.0


def work():
    global slowest
    while time.time() < end:
        started = time.time()
        try:
            run = subprocess.run([program], capture_output=True, text=True, timeout=30)
            text, kind = (run.stdout + run.stderr).strip(), f"exit {run.returncode}"
        except subprocess.TimeoutExpired as error:
            text, kind = (error.stdout or b"").decode().strip(), "hang"
        took = time.time() - started
        with lock:
            slowest = max(slowest, took)
            results[kind] += 1
            if text != "done" or kind != "exit 0":
                results["bad"] += 1
                print(f"{time.time():.1f} {kind} {took:.2f}s: {text}", flush=True)


threads = [threading.Thread(target=work) for _ in range(workers)]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
print(program, workers, dict(results), f"slowest {slowest:.2f}s", flush=True)

#!/usr/bin/env python3
"""Record binary size and startup time baseline for release binaries."""
from __future__ import annotations
import argparse
import os
import statistics
import subprocess
import tempfile
import time
from pathlib import Path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, default=None)
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("binaries", nargs="+", help="label=/path/to/slv")
    args = parser.parse_args()
    lines = ["SLV Rust release baseline", f"runs: {args.runs}", ""]
    with tempfile.TemporaryDirectory(prefix="slv-bench-") as tmp:
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(Path(tmp) / "home"),
            "TMPDIR": tmp,
            "SLV_APP_DATA_DIR": str(Path(tmp) / "app"),
            "NO_COLOR": "1",
            "TERM": "dumb",
        }
        Path(env["HOME"]).mkdir()
        Path(env["SLV_APP_DATA_DIR"]).mkdir()
        for spec in args.binaries:
            label, binary = spec.split("=", 1)
            path = Path(binary)
            size = path.stat().st_size
            runs = []
            for _ in range(args.runs):
                start = time.perf_counter()
                proc = subprocess.run(
                    [str(path), "version"],
                    env=env,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    timeout=30,
                )
                runs.append(time.perf_counter() - start)
                if proc.returncode != 0:
                    raise SystemExit(f"{label}: version failed")
            lines.append(
                f"{label}: size={size} bytes ({size / (1024 * 1024):.1f} MiB), "
                f"startup_mean={statistics.mean(runs) * 1000:.1f} ms, "
                f"startup_median={statistics.median(runs) * 1000:.1f} ms"
            )
    text = "\n".join(lines) + "\n"
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(text)
    print(text, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

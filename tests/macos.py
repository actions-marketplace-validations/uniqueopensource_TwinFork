"""Requires APFS, Xcode command-line tools and Seatbelt."""

import json
from pathlib import Path
import subprocess
import tempfile

cli = Path("target/debug/twinfork").resolve()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp).resolve()

    def tf(*args, code=0):
        result = subprocess.run(
            [cli, "--json", *args], cwd=root, text=True, capture_output=True, timeout=20
        )
        assert result.returncode == code, (result.stdout, result.stderr)
        return json.loads(result.stdout)

    assert tf("doctor")["materialization"] == "clonefile"
    assert tf("doctor")["sandbox"]["available"]
    (root / "src").mkdir()
    (root / "src/probe.c").write_text("""
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>
#include <sys/socket.h>
#include <sys/time.h>
int main(void) {
  struct timespec t;
  struct timeval tv;
  if(clock_gettime(CLOCK_REALTIME,&t)||gettimeofday(&tv,NULL)) return 1;
  if(socket(AF_INET,SOCK_STREAM,0)>=0 || getenv("HOME")==NULL) return 2;
  printf("%lld %lld %u\\n",(long long)t.tv_sec,(long long)tv.tv_sec,arc4random());
  return 0;
}""")
    subprocess.run(["clang", "src/probe.c", "-o", "src/probe"], cwd=root, check=True)
    tf("init")
    tf("up", "--offline")

    def probe():
        return tf("exec", "base", "--deterministic", "--", "./src/probe")["stdout"]

    sample = probe()
    assert sample.startswith("1700000000 1700000000 "), sample
    assert probe() == sample
    tf("exec", "base", "--", "/bin/sh", "-c", "echo child > src/probe.c")
    assert "#include" in (root / "src/probe.c").read_text()
    tf("exec", "base", "--", "/bin/sh", "-c", "echo blocked > install.pth", code=2)
    print("APFS file cloning, Seatbelt and DYLD trace passed")

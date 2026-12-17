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

    health = tf("doctor")
    assert health["materialization"] == "clonefile", health
    assert health["sandbox"]["available"], health["sandbox"]
    (root / "src").mkdir()
    (root / "src/probe.c").write_text("""
#include <stdio.h>
#include <stdlib.h>
#include <errno.h>
#include <netinet/in.h>
#include <time.h>
#include <unistd.h>
#include <sys/socket.h>
#include <sys/time.h>
int main(void) {
  struct timespec t;
  struct timeval tv;
  if(clock_gettime(CLOCK_REALTIME,&t)||gettimeofday(&tv,NULL)) return 1;
  if(getenv("HOME")==NULL) return 2;
  int fd = socket(AF_INET,SOCK_STREAM,0);
  if(fd>=0) {
    struct sockaddr_in dst = {0};
    dst.sin_family=AF_INET;
    dst.sin_port=htons(12345);
    dst.sin_addr.s_addr=htonl(INADDR_LOOPBACK);
    if(connect(fd,(struct sockaddr *)&dst,sizeof(dst))==0) return 3;
  }
  if(errno!=EPERM && errno!=EACCES) { perror("Seatbelt network denial"); return 4; }
  if(fd>=0) close(fd);
  printf("%lld %lld %u\\n",(long long)t.tv_sec,(long long)tv.tv_sec,arc4random());
  return 0;
}""")
    subprocess.run(["clang", "src/probe.c", "-o", "src/probe"], cwd=root, check=True)
    tf("init")
    tf("up", "--offline")

    def probe():
        data = tf("exec", "base", "--deterministic", "--", "./src/probe")
        assert data["ok"], data
        return data["stdout"]

    sample = probe()
    assert sample.startswith("1700000000 1700000000 "), sample
    assert probe() == sample
    tf("exec", "base", "--", "/bin/sh", "-c", "echo child > src/probe.c")
    assert "#include" in (root / "src/probe.c").read_text()
    tf("exec", "base", "--", "/bin/sh", "-c", "echo blocked > install.pth", code=2)
    print("APFS file cloning, Seatbelt and DYLD trace passed")

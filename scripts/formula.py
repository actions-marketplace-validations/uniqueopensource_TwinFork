"""Render the tap formula exclusively from locally verified release artifacts."""

import hashlib
import json
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]
release = Path(sys.argv[1])
version = json.loads((root / "package.json").read_text())["version"]
print(f"""class Twinfork < Formula
  desc "Branch, compare and replay local test environments"
  homepage "https://github.com/uniqueopensource/TwinFork"
  version "{version}"
  license "MIT"

  depends_on "openssl@3"
""")
for os, platform in (("macos", "darwin"), ("linux", "linux")):
    print(f"  on_{os} do")
    for arch, cpu in (("arm", "arm64"), ("intel", "x64")):
        name = f"TwinFork-{version}-{platform}-{cpu}.tar.gz"
        checksum = hashlib.sha256((release / name).read_bytes()).hexdigest()
        print(f"""    on_{arch} do
      url "https://github.com/uniqueopensource/TwinFork/releases/download/v{version}/{name}"
      sha256 "{checksum}"
    end""")
    print("  end\n")
print("""  def install
    bin.install "twinfork"
    pkgshare.install "docs", "examples", "schemas"
  end

  test do
    system bin/"twinfork", "init"
    system bin/"twinfork", "up", "--offline"
    assert_match "base", shell_output("#{bin}/twinfork status base --json")
  end
end""")

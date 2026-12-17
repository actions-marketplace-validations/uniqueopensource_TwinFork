#!/usr/bin/env bash
set -euo pipefail
cd "$RUNNER_TEMP"
curl -fLsS --retry 3 -o kafka.tgz https://archive.apache.org/dist/kafka/4.0.0/kafka_2.13-4.0.0.tgz
echo '00722ab0a6b954e0006994b8d589dcd8f26e1827c47f70b6e820fb45aa35945c19163b0f188caf0caf976c11f7ab005fd368c54e5851e899d2de687a804a5eb9  kafka.tgz' | sha512sum -c -
tar xzf kafka.tgz
echo "KAFKA_HOME=$PWD/kafka_2.13-4.0.0" >> "$GITHUB_ENV"
curl -fLsS --retry 3 -o redpanda.deb https://linux.pkg.redpanda.com/apt/pool/redpanda-apt/redpanda_26.3.2-1_amd64_42b037fe1b4574264b634b31db633606.deb
echo '5737129f0cc3b84fc722a0f5fee070f04225bfd53b89cbfc8a942de3293ace59  redpanda.deb' | sha256sum -c -
dpkg-deb -x redpanda.deb "$PWD/rp"
cat > "$PWD/redpanda" <<'RUN'
#!/bin/sh
p="$(cd "$(dirname "$0")"/rp/opt/redpanda && pwd)"
exec "$p/lib/ld.so" --library-path "$p/lib" "$p/libexec/redpanda" "$@"
RUN
chmod +x "$PWD/redpanda"
echo "REDPANDA_BIN=$PWD/redpanda" >> "$GITHUB_ENV"

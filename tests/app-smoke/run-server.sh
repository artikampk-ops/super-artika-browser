#!/bin/bash
# Local ARTIKA test server (pinned copy in tests/server) on 127.0.0.1:8787 with a temp DB.
# Needs tests/app-smoke/test-server.json (see README.md). Run inside Linux/WSL or any
# machine with Python 3.9+.
set -e
cd "$(dirname "$0")"
mkdir -p /tmp/artika-test
eval "$(python3 -c 'import json;d=json.load(open("test-server.json"));print(" ".join(f"export {k}={v}" for k,v in d.items() if k.startswith("ARTIKA")))')"
export ARTIKA_DB_PATH=/tmp/artika-test/artika.db ARTIKA_REQUIRE_DEVICE_APPROVAL=1 ARTIKA_DISABLE_TOKEN_ADMIN=1 ARTIKA_USE_BUNDLED_RELEASE=0
exec python3 -I ../server/artika_admin.py --host 127.0.0.1 --port 8787

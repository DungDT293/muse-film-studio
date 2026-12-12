#!/usr/bin/env bash
# macOS / Linux
cd "$(dirname "$0")"
[ -x .venv/bin/python ] || python3 -m venv .venv
.venv/bin/python -m pip install -q -r requirements.txt
echo "Muse Film Studio: http://127.0.0.1:8765"
.venv/bin/python -m uvicorn app.main:app --host 127.0.0.1 --port 8765

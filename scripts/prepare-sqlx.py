"""Check or refresh SQLx metadata against Heiko's current schema."""

import os
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

store = Path(__file__).resolve().parents[1] / "crates/heiko-store-sqlite"
with tempfile.TemporaryDirectory(prefix="heiko-sqlx-") as temp:
    db = Path(temp).resolve() / "runs.db"
    connection = sqlite3.connect(db)
    try:
        connection.executescript((store / "schema.sql").read_text())
    finally:
        connection.close()
    subprocess.run(
        ["cargo", "sqlx", "prepare", *sys.argv[1:], "--", "--locked", "-p", store.name],
        cwd=store,
        env=dict(os.environ, DATABASE_URL=f"sqlite://{db}", SQLX_OFFLINE="false"),
        check=True,
    )

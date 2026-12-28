# heiko-store-sqlite

The SQLite implementation of [heiko-store](../heiko-store). Call
`open(path).await` for a local file or `memory().await` for an isolated
in-memory store. Both return a shared `heiko_store::Store` and initialize
the [same schema](schema.sql). Use `SqliteStore::open` if you also need
`writer_stats` to measure contention.

[Session storage](../../docs/reference/storage.md) explains the write
transactions, transcript replay and how to refresh the offline SQLx
metadata. The [store tests](tests/store.rs) exercise the contract against
a model in memory and across file reopens.

```sh
python3 scripts/prepare-sqlx.py --check
cargo nextest run -p heiko-store-sqlite
```

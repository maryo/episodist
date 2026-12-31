# Examples

Runnable, documented examples of the `rlibtorrent` API. Each file starts with a header that explains the
feature, the jlibtorrent class it mirrors and how to run it. Run one with

```
cargo run -p frostwire-rlibtorrent --example <name>
```

CI builds all of them (`make examples`, part of `make gates`). `make run-examples` runs the offline ones.

**Offline** means the example uses only loopback (two sessions in one process, a private DHT of two or three
nodes, a tiny HTTP server) and needs no internet and no other software. Examples that can use the real network
say so in their header and in the table, take their input from the command line, and are never run by CI.

| Example | What it shows | jlibtorrent | Network |
|---|---|---|---|
| [`create_torrent`](create_torrent.rs) | Creating v1, v2 and hybrid `.torrent` files | `TorrentBuilder` | offline |
| [`v1_vs_v2`](v1_vs_v2.rs) | Info hashes of v1, v2 and hybrid torrents, their magnet links | `InfoHash`, `Sha1Hash`, `Sha256Hash` | offline |
| [`download_from_file`](download_from_file.rs) | Downloading a `.torrent` file | `SessionManager.download` | offline demo, real network with arguments |
| [`download_magnet`](download_magnet.rs) | Downloading a magnet link, fetching the metadata first | `AddTorrentParams.parseMagnetUri` | offline demo, real network with arguments |
| [`monitor_alerts`](monitor_alerts.rs) | Alert listeners with type filters, status snapshots, session statistics | `AlertListener`, `TorrentStatus`, `SessionStats` | offline |
| [`priorities`](priorities.rs) | File and piece priorities, staged downloads | `TorrentHandle.prioritizeFiles`, `piecePriority`, `Priority` | offline |
| [`save_session`](save_session.rs) | Saving the session state and each torrent's resume data | `SessionManager.saveState`, `saveResumeData` | offline |
| [`resume_session`](resume_session.rs) | Restoring a session and its torrents from saved state | `SessionParams`, `AddTorrentParams.readResumeData` | offline (run `save_session` first) |
| [`dht_announce`](dht_announce.rs) | Announcing an info hash to the DHT and finding its peers | `SessionManager.dhtAnnounce`, `dhtGetPeers` | offline, real DHT with `--public` |
| [`dht_immutable_item`](dht_immutable_item.rs) | Storing and fetching immutable items (BEP 44) | `SessionManager.dhtPutItem`, `dhtGetItem` | offline, real DHT with `--public` |
| [`dht_mutable_item`](dht_mutable_item.rs) | Mutable items with ed25519 keys, salts, sequence numbers and signature checks (BEP 44) | `Ed25519`, `SessionManager.dhtPutItem`, `dhtGetItem` | offline, real DHT with `--public` |
| [`mutable_torrent`](mutable_torrent.rs) | A torrent pointer in a mutable item that the publisher updates and a follower tracks (BEP 46) | `Ed25519`, `dhtGetItem`, `AddTorrentParams` | offline |
| [`web_seeds`](web_seeds.rs) | Web seeds (BEP 19): in the `.torrent`, in the params, on a running torrent; an HTTP-only download | `TorrentBuilder.addUrlSeed`, `TorrentHandle.addUrlSeed` | offline |
| [`i2p`](i2p.rs) | I2P settings, I2P-only torrents, how the router (SAM bridge) must be reachable | `SettingsPack`, `PeerNetworks`, `TorrentFlags` | needs an I2P router for the session part; never run by CI |
| [`ip_filter`](ip_filter.rs) | Blocking address ranges on a session | `IpFilter` | offline |
| [`network_info`](network_info.rs) | Network interfaces, routes and the gateway | `EnumNet` | offline |
| [`scrape_bloom_filter`](scrape_bloom_filter.rs) | BEP 33 bloom filters for DHT scrapes | `bloom_filter_128`, `bloom_filter_256` | offline |

[`common/mod.rs`](common/mod.rs) holds the helpers the examples share (a scratch directory, loopback sessions,
a seed, a private DHT).

The API each example uses is documented in the crate docs; the type mapping from jlibtorrent is in the crate
level documentation and in [`docs/PARITY.md`](../../docs/PARITY.md).

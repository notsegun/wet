# wet architecture

## Design goals

wet replaces complex remote file browsers, webviews, and polling loops with a single purpose-built push transfer architecture:

1. **Zero-configuration LAN discovery** without manual IP addresses or QR codes.
2. **One-time mutual trust** so personal devices transfer automatically in both directions.
3. **Near line-rate throughput** for both bursts of small photos and multi-gigabyte videos/folders.
4. **Featherweight idle footprint** via event-driven async I/O and native platform UIs (GTK4/Libadwaita on Fedora, Jetpack Compose on Android).

## Protocol v2 (`wet-core`)

### Discovery
- 100% async event-driven `tokio::net::UdpSocket` on UDP port `48321`, IPv4 multicast `239.255.79.79` plus subnet broadcasts.
- Three compact JSON packets: `hello`, `probe`, and `bye`.
- Opening the desktop window or Android share sheet fires a single `probe`, eliciting immediate unicast + multicast `hello` responses (< 100 ms discovery).
- Steady-state beacon interval is 4 seconds with a 15-second peer TTL and an immediate `bye` on shutdown.
- Offline trusted peers are gently re-probed at their last known IP every 12 seconds as a fallback on multicast-filtering networks.

### Identity & mutual one-time trust
- Each device generates a self-signed ECDSA P-256 certificate on first run (`0600` permissions). Its SHA-256 DER digest is the device's transport identity.
- All HTTP traffic runs over TLS 1.3 (`rustls` + `ring`) with exact certificate fingerprint pinning.
- During one-time trust (`POST /v1/trust/request`), the initiator sends a fresh nonce and a 256-bit `reverse_token`. Both sides compute a 6-digit verification code (`SHA-256("wet-trust-v2" || certA || certB || nonceA || nonceB) mod 1_000_000`).
- Approving once on the receiver issues a 256-bit `outgoing_token` and persists both tokens on both peers, establishing permanent mutual trust in both directions.
- Dropping or sharing files to an untrusted device automatically starts the trust handshake and begins transferring the instant the receiver taps **Trust**.

### Push transfer pipeline
1. **Batch offer (`POST /v1/transfer/offer`)**:
   - Declares subdirectories and files with a sub-millisecond `quick_sig` (`BLAKE3(size || first_64KiB || last_64KiB)`), plus full `blake3` for files <= 4 MiB.
   - Receiver sanitizes all relative paths (blocking `..`, NUL bytes, symlinks, and escapes outside `destination_dir`), creates subdirectories, skips identical existing files, disambiguates differing duplicates as `name (1).ext`, and inspects `<destination_dir>/.wet-partial/` for resumable chunks.
   - Receiver registers a live incoming `TransferJob` immediately so both sender and receiver see real-time progress, speed, and ETA.
2. **Small files <= 4 MiB (fast single-shot path)**:
   - Sent in a single `PUT /v1/transfer/{batch_id}/file/{index}` with `X-Wet-Blake3` over a persistent keep-alive TLS pool (up to 6 concurrent files).
   - Receiver verifies size and BLAKE3, writes temp file inside `.wet-partial/`, and atomically `rename(2)`s into destination.
3. **Large files > 4 MiB (parallel chunked streaming)**:
   - 8 MiB chunks streamed concurrently over pooled TLS keep-alive sockets using lock-free shared `pread`/`pwrite` handles (`FileExt::read_exact_at` / `write_all_at`).
   - Every chunk carries `X-Wet-Chunk-Blake3`; corrupt chunks are rejected and retried with exponential backoff.
   - Full-file BLAKE3 is computed concurrently on the sender while chunks fly, then verified on `POST /v1/transfer/{batch_id}/file/{index}/commit` before atomic rename.
   - Interrupted transfers keep `.part` and `.meta` in `<destination_dir>/.wet-partial/` and resume seamlessly from already-received chunks on the next attempt.
4. **Completion (`POST /v1/transfer/{batch_id}/complete`)**:
   - Marks the receiver's transfer complete, emits `TransferFinished` for desktop/Android notifications, and cleans up `.wet-partial/` when empty.

## Platform hosts

- **Fedora Linux (`desktop/`)**: Rust + GTK4 + Libadwaita (`adw::Application`), single-instance D-Bus activation, native `gtk4::DropTarget` (`gdk::FileList`), native XDG Portal `gtk4::FileDialog`, `ksni` StatusNotifierItem system tray, XDG autostart (`~/.config/autostart/wet.desktop`), desktop notifications, and ~52 MB RSS in background daemon mode.
- **Android (`android/`)**: Kotlin + Jetpack Compose (Material 3) + JNI to `libwet_core.so`, native `ACTION_SEND` / `ACTION_SEND_MULTIPLE` overlay (`ShareActivity`), `WetService` foreground service with `WifiManager.MulticastLock`, persisted destination folder + `MANAGE_EXTERNAL_STORAGE` / SAF tree fallback, and `MediaScannerConnection` gallery indexing.

# QUIC + Pairing — Design Sketch

**Status:** draft, not yet implemented.
**Owner:** TBD.
**Tracking:** roadmap "Replace prototype TCP transport with authenticated encrypted transport."

This is a design sketch, not a spec. It picks libraries, names invariants, and describes a phased migration. Open questions are called out inline.

---

## 1. Why we're doing this

The current TCP transport is unauthenticated newline-delimited JSON on port 8080. Concretely, that means:

- Any peer on the LAN that can reach the port can dispatch tasks (file transfer, math, and — when the `shell-tasks` feature is on — arbitrary shell commands).
- There is no way to tell two peers apart cryptographically. The mDNS `node_id` is a UUID the peer chose, so it can be impersonated.
- All payloads are in cleartext, including file transfers.

Until this is fixed, `shell-tasks` has to stay off by default and the README has to keep telling users it's a prototype. This document plans the fix.

## 2. Goals and non-goals

**Goals**
1. Authenticated peer identity that survives reboots.
2. Encrypted transport for all node-to-node traffic.
3. A first-time pairing flow a non-expert can complete in < 60 s on two laptops.
4. Detection of pubkey-mismatch (impersonation) on subsequent reconnects.
5. Incremental migration — TCP keeps working until QUIC is ready.

**Non-goals (this round)**
- Multi-tenant or per-cluster trust roots. Sangam is small-mesh; TOFU is enough.
- Internet-scale NAT traversal. LAN-only for now.
- Hardware-backed keys (TPM, Secure Enclave). Nice to have later; defer.
- Forward-secrecy guarantees beyond what QUIC's key schedule already provides.

## 3. Library choice

| Option | Verdict |
|---|---|
| **`quinn`** | **Pick this.** Pure Rust, mature, Tokio-native, used by `iroh`/`quilkin`. Permissive licence (Apache-2.0/MIT). API maps cleanly to our existing per-message handler model. |
| `s2n-quic` | AWS-backed, also pure Rust, but smaller adoption in our part of the ecosystem and a bigger transitive footprint than quinn. No clear reason to prefer it for a LAN mesh. |
| `msquic` (FFI) | Microsoft, C-based, mature, but pulls a C build dep onto every Sangam contributor. Friction outweighs gain. |

We'll add `quinn = "0.11"`, `rustls = "0.23"` (no defaults; we drive the cert path manually), and `rcgen = "0.13"` for self-signed cert generation behind a long-lived Ed25519 key.

## 4. Identity

Each node generates an **Ed25519 keypair on first run** and persists it at `$XDG_DATA_HOME/sangam/identity.key` (Linux) or the OS equivalent.

```text
NodeIdentity {
    private_key: Ed25519PrivateKey,    // 32 bytes, written 0o600
    public_key:  Ed25519PublicKey,     // 32 bytes
    fingerprint: blake3(public_key)[..16],  // 16 bytes hex = 32 chars
}
```

The **fingerprint** (16 bytes of blake3 over the pubkey) is the new node identity for everything that previously used the random UUID. It's the value advertised over mDNS, the value displayed in the UI, and the value the user copies during pairing. Use blake3 not SHA-256 because it's already in our likely dep set via rustls and is faster on arm.

For QUIC, we generate a self-signed X.509 cert at startup whose `SubjectPublicKeyInfo` contains the Ed25519 pubkey, signed by the same Ed25519 key. We never reuse the cert; it's regenerated per-process. The pubkey is the only thing that matters; the cert is just QUIC's wrapping format.

**Why Ed25519 not Ecdsa-P256:** smaller keys, faster verify, no curve-choice footguns. rustls supports Ed25519 in TLS 1.3 since 0.22.

## 5. mDNS contract changes

The current TXT record:
```
node_id=<uuid>
cpu=<n>
ram_gib=<n>
```

The new TXT record:
```
node_id=<fingerprint>     # 32 hex chars; replaces the UUID
proto=quic1               # transport advertised on this port
cpu=<n>
ram_gib=<n>
```

`proto` is a coarse capability tag so a TCP-only client can skip a QUIC peer cleanly during the dual-stack phase. We do **not** put the full pubkey in the TXT record (mDNS payloads are size-constrained and we'd rather discover-then-fetch).

Discovery now goes:
1. Resolve mDNS service.
2. Pick LAN address as today.
3. **New step:** open a QUIC connection. The server presents its self-signed cert. We extract the Ed25519 pubkey from the cert.
4. Verify `blake3(pubkey)[..16] == TXT.node_id`. If not, hard-fail and log — that's a misconfigured peer or an active impersonator.
5. Look up the pubkey in the **trust store** (see §6). If unknown, the connection stays in the *unpaired* state and only carries pairing-protocol frames; no tasks flow.

## 6. Trust store and pairing

A simple JSON file at `$XDG_DATA_HOME/sangam/peers.json`:

```json
{
  "peers": {
    "<fingerprint>": {
      "pubkey": "<base64>",
      "name": "alex-mbp",
      "paired_at_ms": 1735689600000,
      "last_seen_ms": 1735776000000
    }
  }
}
```

**Pairing flow (PIN, default):**

1. User clicks "Pair with peer X" in the UI on **node A**.
2. Node A generates a 6-digit PIN, displays it, and starts a one-shot pairing listener on a fresh QUIC stream.
3. User opens node B's UI, sees the unpaired peer A in the list, clicks "Pair", types the PIN.
4. The two nodes run a **SPAKE2** exchange keyed on the PIN. SPAKE2 is the right primitive — it lets a low-entropy shared secret authenticate a high-entropy session without leaking the PIN to a passive attacker, and rate-limits to one online guess per attempt.
5. On success, each side adds the other's pubkey to its trust store and the connection upgrades from *unpaired* to *paired*. Tasks can now flow.

**Pairing flow (QR, optional):**

QR encodes `sangam://pair?fp=<fp>&pubkey=<b64>&addr=<ip:port>`. Scanning skips the PIN and writes the trust store directly. Useful for scripted setup, bring-your-own-cluster scenarios, and accessibility.

**TOFU on subsequent connects:** if the pubkey we get from QUIC matches what the trust store has for that fingerprint, fine. If the fingerprint matches but the pubkey is different, **refuse the connection** and surface a "peer identity changed" warning in the UI. That's the impersonation alarm.

**Open question:** do we want a separate "revoke peer" UI, or is "delete the row from peers.json and re-pair" sufficient? Lean towards the latter for v1 — fewer features to build, fewer states to test.

We use the `spake2 = "0.4"` crate for the SPAKE2 implementation; it's audit-light but well-scoped, and the alternative (rolling our own) is much worse.

## 7. Wire protocol on QUIC

QUIC gives us **streams** for free, so we stop multiplexing everything onto one connection by hand:

| Stream | Purpose | Lifetime |
|---|---|---|
| Stream 0 (bidi) | Pairing handshake (SPAKE2 frames). Closed after pairing. | Pairing only |
| Stream N (bidi, per task) | Single Task / Result exchange. Closed at end. | Per-task |
| Stream F (uni, per file) | File transfer payload. Metadata header on a paired bidi stream. | Per-transfer |
| Datagrams | Heartbeats, optional. | Continuous |

Each stream still carries newline-delimited JSON for now — we don't need a binary framing change in the same PR as the transport change. The 1 MiB `MAX_LINE_BYTES` cap from `framing.rs` keeps applying. Down the road we can swap to length-prefixed CBOR or postcard for size and speed.

The current `MessageType` enum stays. `Ping`/`Pong` move to QUIC datagrams (cheaper, unreliable is fine for liveness). Everything else flows as today on its own stream.

## 8. Migration plan

The aim is **no flag day**. Three phases:

### Phase 1 — Add QUIC behind a feature flag
- New `quic-transport` Cargo feature, off by default.
- New module `crates/core/src/networking/quic/` with `client.rs` + `server.rs` mirroring the existing TCP modules.
- mDNS adverts include `proto=quic1` *or* `proto=tcp1` based on which transport is active.
- Pairing UI shipped but optional. TCP path still works for testing/dev.
- Goal: developers can run a quic-paired pair of nodes manually.

### Phase 2 — Default to QUIC, dual-stack support
- Default features flip: `quic-transport` on, TCP behind a `legacy-tcp` feature for backward compat.
- Discovery prefers `proto=quic1` peers; falls back to TCP only if the user opts in.
- All UI flows assume paired QUIC; "unauthenticated TCP" mode is a CLI-only escape hatch.
- `shell-tasks` can ship default-on at this point because the gate it was protecting is now solved.

### Phase 3 — Remove TCP
- Delete the TCP modules, `legacy-tcp` feature, and `framing.rs::MAX_LINE_BYTES` (it'll move into `quic/`).
- mDNS drops the `proto=` tag — there's only one transport.

We can stay in Phase 2 indefinitely if we want to keep TCP for headless CI / single-machine dev. That's fine.

## 9. Threat model

Concretely defended against after this lands:

- ✅ Passive eavesdropper on the LAN reading task payloads or file transfers.
- ✅ Active attacker on the LAN running their own Sangam node and impersonating a paired peer (TOFU mismatch fails the connection).
- ✅ Replay of a previously-captured task (QUIC's per-connection nonces handle this).

**Still in scope, not yet defended:**

- ❌ Compromise of a paired peer's identity key. We have no revocation channel; the user must manually delete the row.
- ❌ A malicious *paired* peer running shell tasks against us. That's an authorisation problem, not an authentication one — needs per-peer ACLs (separate doc).
- ❌ Side-channel on the keyfile (e.g. backup software hoovering up `identity.key`). 0o600 + XDG path is the floor; OS-keyring integration is future work.

## 10. Open questions

1. **Where does the trust store actually live on macOS / Windows?** Linux has XDG; the others need decisions. Probably `~/Library/Application Support/sangam/` and `%APPDATA%\sangam\`.
2. **Do we sign mDNS adverts?** Cheap to add (Ed25519 signature over the TXT record), and it would let us catch a hostile node spoofing the fingerprint *before* connecting. Mild complexity; lean toward yes, but punt to phase 2.
3. **What does the UI show for an unpaired peer?** A "Pair" button is obvious; the harder question is whether to show the peer at all in the cluster-overview list. Probably yes, but greyed out.
4. **Do we need a "shared cluster passphrase" mode** (everyone in the lab uses the same secret) for use cases where pairwise PIN dance is too tedious? Possibly — defer to a v2.
5. **rustls feature flags:** we want `aws-lc-rs` (default) for x86 perf; need to confirm it builds clean on the Tauri targets we care about.

## 11. Effort estimate

Rough, assuming one person:

| Phase | Work | Estimate |
|---|---|---|
| 1 | Identity persistence, QUIC client/server skeleton, pairing UI prototype | 2–3 weeks |
| 2 | Discovery integration, dual-stack toggle, trust store hardening, full test coverage | 2 weeks |
| 3 | TCP removal, doc cleanup, release notes | 2–3 days |

Test coverage will need: an in-memory pair of QUIC endpoints (quinn supports this), SPAKE2 happy-path + wrong-PIN, TOFU mismatch, and a fuzzed framing test (pull in `cargo-fuzz` since we have to anyway).

## 12. Out of scope, named for the record

- **Cluster discovery beyond LAN.** Relays, NAT traversal, internet-routable Sangam — separate effort.
- **Workload sandboxing.** Even with QUIC + pairing, a paired peer running `Shell` is still running our shell. Sandboxing is the parallel safety lever.
- **Resource-aware admission control.** Knowing a peer is "real" doesn't mean we should accept its tasks if our CPU is at 95%. Scheduler concern, not transport.

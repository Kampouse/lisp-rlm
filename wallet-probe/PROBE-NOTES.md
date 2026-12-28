# Wallet-in-Lisp probe (wallet-probe/)

Feasibility probe: passkey wallet core in lisp-rlm compiled Lisp (`near-compile` → standalone NEAR wasm). NOT production code.

## Results

- **p256 verify works end-to-end**: real @noble/curves v2 signature (`sign(digest, priv, {prehash:false})`, raw 64B r||s) → JSON args (hex) → `hex-decode` in Lisp → `near/p256_verify` host fn → **1**. Tampered msg → 0.
- **Size**: full probe wasm (w_init + w_public_key + w_verify + w_execute_signed with spend ledger + transfer) ≈ **17.7KB** vs 445,868B Rust wallet wasm. At the 10× global-contract rent multiplier: **~1.8 NEAR vs 44.59 NEAR** deploy cost (~25×).
- Host fns available in emitter (`src/wasm_emit/call_near_crypto.rs`): `near/p256_verify` (host idx 55, **protocol 85+**), `near/ed25519_verify` (idx 24), `near/sha256`; `near/transfer` (promise_batch_action_transfer 44); storage `near/kv`/`near/kv-get`; `near/json_get_str`; `hex-decode`/`hex-encode`; `str->num`; `near/random_seed`.

## Blocker: let-bound buffer aliasing (compiler bug)

```lisp
(let ((sig (hex-decode a)) (msg (hex-decode b)) (pkb (hex-decode c)))
  (near/p256_verify sig msg pkb))   ; → 0 (wrong bytes reach the host)
```

- Proven: `hex-encode(pkb)` in the same expression returns the **signature's** bytes (buffer reuse, no copy on untag/bind).
- Lengths survive (64/32/33) but content is clobbered.
- Workaround (probe uses it, `w-verify-raw`): single nested expression, no `let`:
  `(near/p256_verify (hex-decode (json…sig)) (hex-decode (json…msg)) (hex-decode pk))` → **1**.
- Proper fix: copy-on-untag or per-call fresh buffers in `src/wasm_emit/` (see TASK-COMPILER-HARDENING.md). Money-shaped contracts must not rely on the workaround.

## v3 — session keys + `p256:<base58>` handshake (2026-12-28, landed)

- **Key format matches the Rust wallet**: `w_init` takes `p256:<base58 of 33B SEC1 compressed>`, stores it verbatim (`w_public_key` returns the `p256:` form), decodes to hex in `w:pk33` for verify. Decoded length ≠ 33 → "bad format". Needs `base58-decode` — wired into checker scope (types.rs) + compile gate (helpers.rs).
- **Session keys**: ONE ed25519 session key in `w:sk`, registered/removed by the PASSKEY (`w_add_session` / `w_rm_session`, p256 sigs over `npw-lisp-a/r:<nonce>…`); session spends sign ASCII `npw-lisp-s:<nonce>:<amt>` directly (no prehash — ed25519). Shared nonce counter = strictly ordered ops.
- **ed25519_verify emitter guard** (call_near_crypto.rs, same pattern as p256): real nearcore host ABORTS the whole call on sig≠64B/pk≠32B ("invalid public key length") — the mock host returns 0 and does NOT reproduce this. Emitter now pre-validates and yields tagged 0 as the subexpression value. Caught live when the cleared `w:sk` ("") hit the host. Regression: `eok`/`eshortpk`/`eshortsig` exports.
- Args now evaluated exactly once (double-eval smell fixed like p256).

Battery (mock AND on-chain gkfund1): init `p256:` form ✓ → raw-hex rejected → owner spend → add session (passkey) → session spend → replay rejected → rm → session spend now **graceful "bad session sig"** (was host abort pre-guard) → owner still works. Ledger exact: 7+1+2+1 = 14, nonce 11. gkfund1 needs ~0.26 NEAR rent for 74.6KB code (funded 1 NEAR from gork, tx `8Qe89zia…`).

Test fixture keys: /tmp/wv2.json (owner p256 priv), /tmp/wv3.json (session ed25519 priv — probe-only, testnet).

## Money path v2 — replay protection + sig-bound amount (2026-12-28, landed)

`w_execute_signed(sig, nonce, amt)`:
- signature covers `sha256("npw-lisp-v1:<nonce>:<amt>")` — amt comes from the SIGNED set (v1 took amt from unsigned JSON: sign once, drain forever)
- strict nonce+1 gate over `w:nonce` (cheap check first — replays never pay for verify); failed calls don't burn the nonce
- `w_nonce` view added; `near/sha256` composes with `str-cat`/`to-string` in-argument

Battery (mock AND on-chain gkfund1): exec(1,5)="ok" → replay(1)="bad nonce" → skip(5)="bad nonce" → amt-swap (sig over (2,1), args amt=99)="bad sig", nonce stays 1 → exec(2,1)="ok" → w_spent=7, w_nonce=2. Real yoctoNEAR transfers hit gork on-chain.

Test fixture keypair: /tmp/wv2.json (probe-only, testnet).

## Emitter fixes (2026-12-28, landed)

1. **hex-encode static buffer → runtime heap** (`call_string.rs`): dst now `heap_bump_runtime(src_len*2)` — unique per call, safe to escape through let bindings/str-cat args. Regression: `regress/buffers.lisp` `hlet` (nested-let, the exact probe failure) = "1122|3344" in mock AND on-chain.
2. **base64-decode static buffer → runtime heap** (same pattern, worst-case `ceil(src/4)*3+3` reserve). `b64d` = "616263" mock + on-chain.
3. **near/kv int-only guard** (`call_near_storage.rs`): value tag `(v & 7) != TAG_NUM` → `unreachable` trap. String values previously persisted a dangling (tag,len,ptr) cell = zeros cross-execution. Mock + on-chain (gkfund2): `kvi` = "7" OK, `kvstr` = wasm unreachable trap.

On-chain regression fixture: **gkfund2.testnet** (code hash `ESGWZrg3xEKYqQE6DCSV16fDbXKDcXkV7Ji7fvcpADTa`, 7,705 bytes, ~1.09 NEAR). Re-run: views hcat/hlet/b64d + txs kvi/kvstr.

**Gotchas found while fixing:**
- `target/release/near-compile` was a STALE Oct-17 copy — the real bin target is `compile`; refresh with `cp target/release/compile target/release/near-compile`. The wallet probe on gkfund1 was built by the old copy (byte-identical output here because wallet.lisp avoids the fixed paths).
- `base64-encode`, `base64url-decode`, `base58-decode` emitter arms exist but are NOT wired into checker scope — unreachable from source (latent static buffers there, now also converted to runtime heap).
- **str-repeat** (`call_string.rs`): dst = `emit_rtheap_alloc(dst_i, total_size_local)` — exact runtime size. The old static 4096 buffer aliased across same-site calls AND silently wrote past its reserve when src_len*count > 4096, corrupting neighbors. Verified mock + on-chain (gkfund2): `srep`="ababab", `srep0`="[]", `sbig` (100-char literal ×50 = 5000 bytes, past the old 4096 reserve) returns the exact string; count=0 path OK.
- `near/kv` arg order (bytecode layer): `(near/kv val prefix part1 part2 …)`; wasm_emit arm concats parts to the key. Prefer `near/storage-set/get` for strings regardless.

## Remaining (low priority)
- `near/kv` writes still ProhibitedInView (host rule, not a bug).
- **p256_verify length pre-validation DONE** (`call_near_crypto.rs`): sig≠64B or pk≠33B now yields 0 as the subexpression value (Block(Result i64) + Br guard) instead of the host's P256VerifyInvalidInput trap aborting the whole call. One malformed input used to kill e.g. the wallet's `(if (= 1 (near/p256_verify …)))` — now it takes the "bad sig" branch. Msg stays any-length (content-checked by host). Verified mock + on-chain gkfund2: vok=1, vshortpk=0, vshortsig=0; ed25519_verify needed no guard (host already rejects gracefully).

- **ON-CHAIN DEPLOY (2026-12-28, gkfund1.testnet) — full pass.** deploy `2SmCkcjGVKCGKUzssghDUjDijv1LgJShNocwSaAbcuoE`; w_init OK; `w_public_key` view returns key; `w_verify` GOOD=**1** / tampered=**0** (real nearcore p256_verify, protocol 85+ live on testnet, prehash semantics = mock parity); `w_execute_signed` → "ok" (tx `FfoY17KbJsqeLwGtNbNKQxWSrwiefEddveLsL9LbWQJ9`, 1 yocto transferred, ledger `w_spent` = 1).
- **`near/kv` is INT-ONLY**: stores the value as an 8-byte TAGGED i64 (call_near_storage.rs ~line 1050: `val_len=8, STORAGE_BUF`). A string value stores a dangling (tag,len,ptr) — same-tx reads still resolve (heap alive), cross-execution reads return zeros. String storage = `near/storage_set`/`near/storage_get` (write-through cache, flushed at the export boundary; crosspost-prod path).
- **Buffer clobber, on-chain only**: running `str=` on a let-bound buffer zeroed the value written afterwards (w_init stored 66 NUL bytes; mock did NOT reproduce — mock memory model differs). Rule: re-read args fresh at the consumption site; no string predicates on let-bound buffers.
- `near/p256_verify` **traps on invalid input** (P256VerifyInvalidInput: sig≠64B / pk≠33B) instead of returning 0 — pre-validate lengths in the contract.
- Money-safety gate denies bare `(near/json_get_str "k")` reads; `?? fallback` from the lint message is NOT valid syntax (undefined var) — the accepted shape is wrapping in `(default X "")` (checker's `in_default` exemption) or the 3+ arg buffer form.
- Sequencing form is `begin` (not `do`). `str=` and `str-len` exist. `near-kit`: `transaction(signerId)` — the builder account IS the signer; contract goes in the action (`functionCall('contract', …)`).
- near-mock semantics (crypto_real.rs): p256_verify = PrehashVerifier over the raw 32B digest, 33B sec1 compressed key, 64B r||s. Gas ≈ 1.44 Tgas per verify. `@noble/curves` v2 `sign()` hashes internally by default — pass `{prehash:false}` for prehashed input.
- Deploy cost (regular, non-global): 26KB contract staked ~0.26 NEAR of gkfund1's 0.49 — no 10× multiplier (that's global-publish only). As global it'd be ~2.6 NEAR vs the Rust wallet's 44.59.

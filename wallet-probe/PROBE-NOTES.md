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

## v4 — "fully work" pass (2026-12-28, landed)

Four functional gaps in v3, fixed in `wallet.lisp` (10.4KB source → 105,667B wasm, validate ✓):

1. **Signed destination** — v3 sent owner money to the CALLER (a relayed sig paid whoever submitted). v2 money msg = `npw-lisp-v2:<nonce>:<to>:<amt>`, sha256→p256; contract transfers to the signed `to`.
2. **u128 amounts** — v3's `str->num`/i64 path capped at ~9.2e18 yocto ≈ 0.0000092 NEAR. v4 keeps amounts as DECIMAL STRINGS end-to-end: `u128/add` for the ledger, `near/transfer_u128` for the move; sig covers the exact bytes. Guard `w-amt-ok`: non-empty, no "-" prefix, ≠ "0" — runs BEFORE verify (junk amounts never pay for crypto).
3. **Session TTL** — `near/block_timestamp` returns a u128 DECIMAL STRING (ns > 61-bit tagged; Option A ruling) → `w:sk_exp = u128/add(ts, u128/mul(ttl,"1000000000"))`; `w_execute_session` refuses once `NOT (u128/lt ts exp)`. ttl=0 = never expires. Expired calls do NOT burn the nonce (check sits before verify + persist). `w_session_exp` view added.
4. **Takeover-proof init** — v3 `w_init` overwrote `w:pk` with NO auth (any first caller steals a fresh deploy). v4: empty `w:pk` → first-init claim (deploy+init in one atomic near-kit batch closes the window); set `w:pk` → ROTATION: nonce gate + p256 sig over `npw-lisp-k:<nonce>:<newpk>` on the shared counter.

Mock battery (near-mock scenario, `wallet-probe/target/scenario-v4.json`, clock pinned `now=2000000000` + `advance`): 20/21 — the one "fail" was a wrong literal in MY assert (contract computed expiry `2000003600000000000` correctly). Covers: first-init claim, foreign takeover → "bad nonce", amt guards pre-verify, u128-exact owner transfer (1.2e23 yocto > i64 max), replay+amt-swap rejected, deterministic TTL expiry ×2 without burning nonce, rm clears (session call → "bad session sig").

On-chain battery on gkfund1 (nonce 11 → 18): deploy+rotate-same-key in ONE atomic `near.transaction(W).deployContract(...).functionCall('w_init',{public_key,nonce:'12',sig})` batch → see PROBE log below.

Fixture notes: `/tmp/wv2.json` `priv` is a 64-char HEX STRING (not a byte list — Python `len/min/max` mislead); owner pub = `wv2.pk` = on-chain gkfund1 key (`p256:veaJY…`, also stored as `wv3.pk_b58`). `/tmp/wv3.json` `sess_priv` = 32B ed25519 SEED (nacl `fromSeed`). near-mock scenario `expect` matches output OR ANY storage kv substring — use long exact literals, never short fragments ("5" matches storage junk).

## v5 — balance guard (2026-12-28, landed)

Closes the fire-and-forget ledger-drift risk: transfers the balance can't cover are refused BEFORE verify (cheap-first, no nonce burn) in BOTH money paths:

```lisp
;; u128/lt returns a TAGGED BOOL (true=9,false=1): never wrap in (= 1 …) —
;; test via (not …), the session-expiry idiom.
(if (not (u128/lt (near/account_balance_str) amt))
    <verify-and-transfer>
    (near/return_str "insufficient"))
```

- **New builtin `near/account_balance_str`** (host 12 → 16B LE u128 → u128 decimal string): the old int form (`read_u128_low`) truncates balances > 2^64 yocto (~18.4 NEAR). Wired in `call_near_context.rs` (patterned on `attached_deposit_u128`), `types.rs` (insert_mono + `KNOWN_NEAR_FUNCS`), `verifier.rs` allowlist. **ptr-ABI convention CONFIRMED on real nearcore** (the guard read the true balance and blocked oversize live — the register-id worry is closed).
- **near-mock `set_bal` bookkeeping step** (`{"set_bal":"acct","amount":"<u128>"}` seeds/debits `\0near-bal`): mock accounts start at balance 0 (the 1e6 NEAR default belongs to `near-mock.pool.near` only).
- Mock battery `target/scenario-v5.json` (25 steps): **22/22** — insufficient refuses WITHOUT burning the nonce; all v4 regressions green. TTL literal correction: expiry = `2000003600000000000` (v4's stored `2000000003600000000000` was the assert's bug, not the contract's).

**On-chain battery, gkfund1 (v4→v5, real sigs):** atomic deploy+rotate-same-key at nonce 19 ✓ → owner transfer "ok" (0.1 NEAR → gork, `sp:total` exact 1.2e23+1e23=2.2e23) → oversize 9.99e26 yocto → **"insufficient", nonce NOT burned** → `w_add_session` ttl 3600 (sk_exp = chain ts + 3.6e12 ns ✓ on real timestamps) → session oversize 5 NEAR → **"insufficient", nonce NOT burned** → session HAPPY path: `w_execute_session` "ok", nonce 21→22, ledger exact per-yocto (14 v3-era yoctos still faithfully carried: `220100000000000000000014`). gkfund1 ≈ 1.27 NEAR after.

**Gotcha: near-kit float-parses u128 view strings** (`w_spent` shows `2.2e+23`) — raw-RPC `call_function` + base64-decode of the result bytes is the only exact read. The scientific string lives only in the JS layer, never in storage.

## v5b — JSON-quoted `near/return_str` (2026-12-28, landed) — FIXES the float-parse at the source

The emitter emitted BARE string bytes; `JSON.parse` on the near-kit side then saw a numeric literal → `typeof: number | 2.201e+23`. Fix at the EMITTER level: `"near/return_str" =>` arm in `call_core.rs` now JSON-quotes (NEAR/serde convention) so every JSON client reads exact strings:

- alloc `len*6+2` at rt heap; loop `i32.load8_u` src → `i32.store8` dst; escapes: `"`→`\"`, `\`→`\\`, <0x20→`\u00XX` (hex table); returns `(out<<32)|dst` (ptr ABI unchanged).
- **Gotcha that cost the day: the Python rewrite DROPPED the inner If's `Else`** — printable bytes fell through `if b<0x20` with no store and no `out+=1` → all returns came back `""` (only the quotes) while the wasm still validated and looked right in disasm. Loop-entry markers via `log_utf8` proved the body RAN (2× `E` logged) but nothing stuck → restored the `Else` (plain store + `out+=1`). Lesson: after regenerating an If/Else chain, diff the branch STRUCTURE, not just the ops.
- Earlier RMW byte-store attempt produced six stack-unbalanced If-branches (`values remaining on stack`) — plain store8/load8_u (align 0) is the working idiom.
- **Battery**: scenario-v5 **22/22**; afp-clmm fee-ledger suite all green on fresh state (16/16, 14/14, 17/17, 11/11, 9/9, 16/16 — the OLD emitter fails these same scenarios 12/4 etc., they need quoted output). `scenario-v4.json` is a stale v4-era battery (expects pre-guard ordering) — superseded by v5, not chased.
- mock `expect` is substring-contains → quoted values still match (`'19'` ⊂ `"19"`) — no scenario edits needed.
- **On-chain (gkfund1 v5b)**: deploy tx `Bd4mmJRqTsShn11tHsMwBWbmciFLFdL5WWTZZYuu1pMZ` — near-kit `.view('w_spent')` flipped `number 2.201e+23` → `string "220100000000000000000014"` EXACT; `w_nonce` "22", `w_public_key` intact (state preserved, no re-init). Float-parse bug closed at the source.

**Signing procedure for the battery (noble 2.x is a trap):** `@noble/curves` 2.0.1 `sign(digest, priv)` produces sigs the contract (and a from-scratch ECDSA check) REJECT — its self-verify passes but the bytes aren't plain r||s-over-digest; `{prehash:true}` failed on-chain too (supersedes the line-70 note). Battery sigs are made by a ~40-line pure-python P-256 ECDSA signer (single sha256 digest, low-s normalized, hand-verified with the same scalar math); session sigs = tweetnacl `sign.detached(ascii_msg, fromSeed(sess_priv))` — no prehash on the ed25519 path (contract signs the raw `npw-lisp-s:` string). Mock probe lesson: json-provided byte-ish args (hex sig/msg) get mangled by the runner's materialization — embed sig/pk33 as SOURCE LITERALS in probe contracts for crypto tests.

## v6 — fixture loss postmortem + fresh wallet on gkfund6 (2026-12-28)

**Loss:** all v2–v5 fixtures lived in `/tmp` (`wv2.json` owner p256 priv, `wv3.json` session seed) and /tmp was wiped. The original generator created the owner key with `randomBytes(32)` — pure runtime randomness, unrecoverable. gkfund1's owner authority (`p256:veaJYgxK…`) is permanently orphaned: `w_init` re-key needs the old owner's `npw-lisp-k` rotation sig; sessions are dead too. ~1.27 NEAR recoverable only at the ACCOUNT level (the account's own FA key still exists in `~/.near-credentials/testnet/gkfund1.testnet.json` — e.g. DeleteAccount to a beneficiary; note storage persists across contract redeploy, so redeploying does NOT reset `w:pk`).

**Rule (binding):** fixture privkeys NEVER in `/tmp`. Durable home: `~/.lisp-wallet-fixtures/` (0700 dir, 0600 files).

**New wallet (v6):** `gkfund6.gork-agent.testnet` (sub-account — top-level `*.testnet` creation needs the registrar; `CreateAccountNotAllowed` otherwise). Create tx `Epp1cLfJZqJ6SDA6xhevmsNMhRHSm6MJwF6ooPGiMumG`: create + 2 NEAR from gork-agent + own FA key + deploy of the same v5b wasm (`VW2JegdQ…`), all atomic. Owner `p256:22w1VsMJ2SEhxGKRKDEMmkqUF2ofthcCSAtWRHxBupKQa` (fixtures `gkfund6-owner.json`), session key stored in `gkfund6-keys.json`.

**Battery (all on-chain green):** `w_init` → owner pk returned; `w_add_session` (p256 over sha256 `npw-lisp-a:1:<sess>:86400`) → sess key; `w_execute_session` (tweetnacl over ASCII `npw-lisp-s:2:1000000000000000000`) → `"ok"`; views: `w_nonce` `"2"`, `w_spent` `"1000000000000000000"` EXACT, `w_session_key` matches, `w_session_exp` = +86400s. Signer now **committed**: `wallet-probe/p256sig.py` (sign/pub/b58/gen; writes 0600 fixtures; self-verifies each sig). Credential-file gotcha: near-cli FileKeyStore wants `private_key` = base58 of the **64-byte** nacl secretKey (not hex, not the 32-byte seed). drpc 429 handling: raw-fetch wrapper sleeps 60s; near-kit's internal retry can't cover its 60s-window limit — retry whole `.send()` after an existence re-check (idempotent rerun safe).



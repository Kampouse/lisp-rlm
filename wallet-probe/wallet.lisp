;; passkey wallet probe v4 — testnet
;; storage: near/storage_set/get (string path, flush-at-export); near/kv is INT-ONLY (8B tagged).
;; buffer rule: no string predicates on let-bound buffers; nested single-expression forms.
;;
;; Key format (matches the Rust wallet / webauthn wasm handshake):
;;   w_init takes "p256:<base58 of 33-byte SEC1 compressed>" — stored verbatim
;;   in w:pk (w_public_key returns the p256: form), decoded to 33B → hex in
;;   w:pk33 for verify. Wrong decoded length != 33 → "bad format".
;;   TAKEOVER-SAFE: if w:pk is already set, w_init is a key ROTATION —
;;   requires owner p256 sig over sha256("npw-lisp-k:<nonce>:<newpk>") on the
;;   shared nonce counter. Fresh deploys: first caller claims; real deploys
;;   init in the same tx batch as deploy (deploy+init atomic for the funder).
;;
;; Money path v2: sig covers sha256("npw-lisp-v2:<nonce>:<to>:<amt>") —
;; destination is now inside the signature (v3 sent to the caller, so a
;; relayed sig paid whoever submitted). Strict nonce+1 on w:nonce; cheap
;; gates run before verify. Amounts are u128 DECIMAL STRINGS (yocto) end to
;; end — str->num/i64 would cap at ~9.2e18 yocto ≈ 0.0000092 NEAR. Ledger
;; (sp:total) uses u128/add on the exact signed string.
;;
;; Session keys (v4): the passkey registers ONE ed25519 session key with a TTL.
;;   w_add_session(sig,nonce,sess,ttl)  sig = p256 over sha256("npw-lisp-a:<nonce>:<sess>:<ttl>")
;;   w_execute_session(sig,nonce,amt)   sig = ed25519 over ASCII "npw-lisp-s:<nonce>:<amt>"
;;   w_rm_session(sig, nonce)           sig = p256 over sha256("npw-lisp-r:<nonce>")
;; Sessions pay the CALLER only (predecessor = the key holder withdrawing its
;; budget — the agent-payroll model; sessions can never aim funds elsewhere).
;; ttl=0 → never expires; ttl>0 → dead at block_timestamp ≥ w:sk_exp.
;; Session ops share the owner's nonce counter (strictly ordered ops).

(define (w-init)
  (if (str= (default (near/json_get_str "public_key") "") "")
      (near/return_str "missing:public_key")
      (if (= 33 (str-len (base58-decode (str-slice (default (near/json_get_str "public_key") "") 5 (str-len (default (near/json_get_str "public_key") ""))))))
          (if (str= (default (near/storage_get "w:pk") "") "")
              (begin
                (near/storage_set "w:pk" (default (near/json_get_str "public_key") ""))
                (near/storage_set "w:pk33" (hex-encode (base58-decode (str-slice (default (near/json_get_str "public_key") "") 5 (str-len (default (near/json_get_str "public_key") ""))))))
                (near/return_str (default (near/storage_get "w:pk") "")))
              (if (= (str->num (default (near/json_get_str "nonce") "0"))
                     (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
                  (if (= 1 (near/p256_verify
                             (hex-decode (default (near/json_get_str "sig") ""))
                             (near/sha256 (str-cat "npw-lisp-k:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "public_key") "")))
                             (hex-decode (default (near/storage_get "w:pk33") ""))))
                      (begin
                        (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
                        (near/storage_set "w:pk" (default (near/json_get_str "public_key") ""))
                        (near/storage_set "w:pk33" (hex-encode (base58-decode (str-slice (default (near/json_get_str "public_key") "") 5 (str-len (default (near/json_get_str "public_key") ""))))))
                        (near/return_str (default (near/storage_get "w:pk") "")))
                      (near/return_str "bad sig"))
                  (near/return_str "bad nonce")))
          (near/return_str "bad format"))))

(define (w-public-key)
  (near/return_str (default (near/storage_get "w:pk") "")))

(define (w-spent)
  (near/return_str (default (near/storage_get "sp:total") "0")))

(define (w-nonce)
  (near/return_str (default (near/storage_get "w:nonce") "0")))

(define (w-session-key)
  (near/return_str (default (near/storage_get "w:sk") "")))

(define (w-session-exp)
  (near/return_str (default (near/storage_get "w:sk_exp") "0")))

;; read-only: "1"/"0" — verify an arbitrary sig over an arbitrary msg
(define (w-verify)
  (near/return_str (to-string (near/p256_verify (hex-decode (default (near/json_get_str "sig") "")) (hex-decode (default (near/json_get_str "msg") "")) (hex-decode (default (near/storage_get "w:pk33") ""))))))

;; amount guards: non-empty, not "0", no "-" prefix (u128 strings are signed
;; byte-exact by the sig, but the ledger/transfer must never see a junk form)
(define (w-amt-ok amt)
  (if (= 0 (str-len amt))
      0
      (if (str= "-" (str-slice amt 0 1))
          0
          (if (str= "0" amt)
              0
              1))))

;; owner money path: nonce gate → amount guards → verify sig over
;; "npw-lisp-v2:<nonce>:<to>:<amt>" → persist nonce → ledger u128-add →
;; transfer u128 amt to the SIGNED destination
(define (w-execute-signed)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (w-amt-ok (default (near/json_get_str "amt") "")))
          (if (= 0 (str-len (default (near/json_get_str "to") "")))
              (near/return_str "bad to")
              ;; balance guard BEFORE verify (cheap-first): refuse transfers
              ;; the account can't cover — the transfer promise is fire-and-
              ;; forget, so an overdraw would silently desync the ledger.
              ;; u128/lt returns a TAGGED BOOL (true=9,false=1): never wrap
              ;; in (= 1 ...) — test via (not ...), the session-expiry idiom.
              (if (not (u128/lt (near/account_balance_str)
                                (default (near/json_get_str "amt") "")))
                  (if (= 1 (near/p256_verify
                         (hex-decode (default (near/json_get_str "sig") ""))
                         (near/sha256 (str-cat "npw-lisp-v2:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "to") "") ":" (default (near/json_get_str "amt") "")))
                         (hex-decode (default (near/storage_get "w:pk33") ""))))
                  (begin
                    (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
                    (near/storage_set "sp:total" (u128/add (default (near/storage_get "sp:total") "0") (default (near/json_get_str "amt") "")))
                    (near/transfer_u128 (default (near/json_get_str "to") "") (default (near/json_get_str "amt") ""))
                    (near/return_str "ok"))
                  (near/return_str "bad sig"))
              (near/return_str "insufficient")))
          (near/return_str "bad amt"))
      (near/return_str "bad nonce")))

;; owner registers an ed25519 session key (passkey-gated, nonce-gated, TTL'd)
(define (w-add-session)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/p256_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (near/sha256 (str-cat "npw-lisp-a:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "sess") "") ":" (default (near/json_get_str "ttl") "")))
                 (hex-decode (default (near/storage_get "w:pk33") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "w:sk" (default (near/json_get_str "sess") ""))
            ;; block_timestamp returns a u128 DECIMAL STRING (ns > 61-bit
            ;; tagged int) — expiry math stays in u128/string domain.
            (near/storage_set "w:sk_exp"
              (if (= 0 (str->num (default (near/json_get_str "ttl") "0")))
                  "0"
                  (u128/add (near/block_timestamp)
                            (u128/mul (default (near/json_get_str "ttl") "0") "1000000000"))))
            (near/return_str (default (near/storage_get "w:sk") "")))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

;; session money path: ed25519 sig over ASCII "npw-lisp-s:<nonce>:<amt>" —
;; pays the CALLER (predecessor) only; dies once now ≥ w:sk_exp when TTL'd.
;; u128/lt on DECIMAL STRINGS (block_timestamp is a u128 string).
(define (w-execute-session)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (and (not (str= "0" (default (near/storage_get "w:sk_exp") "0")))
               (not (u128/lt (near/block_timestamp) (default (near/storage_get "w:sk_exp") "0"))))
          (near/return_str "session expired")
          (if (= 1 (w-amt-ok (default (near/json_get_str "amt") "")))
              ;; balance guard before verify (see w-execute-signed)
              (if (not (u128/lt (near/account_balance_str)
                                (default (near/json_get_str "amt") "")))
                  (if (= 1 (near/ed25519_verify
                         (hex-decode (default (near/json_get_str "sig") ""))
                         (str-cat "npw-lisp-s:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "amt") ""))
                         (hex-decode (default (near/storage_get "w:sk") ""))))
                  (begin
                    (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
                    (near/storage_set "sp:total" (u128/add (default (near/storage_get "sp:total") "0") (default (near/json_get_str "amt") "")))
                    (near/transfer_u128 (near/predecessor_account_id) (default (near/json_get_str "amt") ""))
                    (near/return_str "ok"))
                  (near/return_str "bad session sig"))
              (near/return_str "insufficient"))
              (near/return_str "bad amt")))
      (near/return_str "bad nonce")))

;; owner removes the session key (passkey-gated, nonce-gated)
(define (w-rm-session)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/p256_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (near/sha256 (str-cat "npw-lisp-r:" (default (near/json_get_str "nonce") "")))
                 (hex-decode (default (near/storage_get "w:pk33") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "w:sk" "")
            (near/storage_set "w:sk_exp" "0")
            (near/return_str "removed"))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

(export "w_init" w-init)
(export "w_public_key" w-public-key)
(export "w_spent" w-spent)
(export "w_nonce" w-nonce)
(export "w_session_key" w-session-key)
(export "w_session_exp" w-session-exp)
(export "w_verify" w-verify)
(export "w_execute_signed" w-execute-signed)
(export "w_add_session" w-add-session)
(export "w_execute_session" w-execute-session)
(export "w_rm_session" w-rm-session)

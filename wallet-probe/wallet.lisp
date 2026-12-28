;; passkey wallet probe v3 — testnet
;; storage: near/storage_set/get (string path, flush-at-export); near/kv is INT-ONLY (8B tagged).
;; buffer rule: no string predicates on let-bound buffers; nested single-expression forms.
;;
;; Key format (matches the Rust wallet / webauthn wasm handshake):
;;   w_init takes "p256:<base58 of 33-byte SEC1 compressed>" — stored verbatim
;;   in w:pk (w_public_key returns the p256: form), decoded to 33B → hex in
;;   w:pk33 for verify. Wrong decoded length != 33 → "bad format".
;;
;; Money path: sig covers sha256("npw-lisp-v1:<nonce>:<amt>"), strict nonce+1
;; over the shared w:nonce counter; cheap gate runs before verify, so replays
;; and re-aims at other amounts both fail.
;;
;; Session keys (v3): the passkey registers ONE ed25519 session key.
;;   w_add_session(sig, nonce, sess)   sig = p256 over sha256("npw-lisp-a:<nonce>:<sess>")
;;   w_execute_session(sig,nonce,amt) sig = ed25519 over ASCII "npw-lisp-s:<nonce>:<amt>"
;;   w_rm_session(sig, nonce)          sig = p256 over sha256("npw-lisp-r:<nonce>")
;; Session ops share the owner's nonce counter (strictly ordered ops).

(define (w-init)
  (if (str= (default (near/json_get_str "public_key") "") "")
      (near/return_str "missing:public_key")
      (if (= 33 (str-len (base58-decode (str-slice (default (near/json_get_str "public_key") "") 5 (str-len (default (near/json_get_str "public_key") ""))))))
          (begin
            (near/storage_set "w:pk" (default (near/json_get_str "public_key") ""))
            (near/storage_set "w:pk33" (hex-encode (base58-decode (str-slice (default (near/json_get_str "public_key") "") 5 (str-len (default (near/json_get_str "public_key") ""))))))
            (near/return_str (default (near/storage_get "w:pk") "")))
          (near/return_str "bad format"))))

(define (w-public-key)
  (near/return_str (default (near/storage_get "w:pk") "")))

(define (w-spent)
  (near/return_str (default (near/storage_get "sp:total") "0")))

(define (w-nonce)
  (near/return_str (default (near/storage_get "w:nonce") "0")))

(define (w-session-key)
  (near/return_str (default (near/storage_get "w:sk") "")))

;; read-only: "1"/"0" — verify an arbitrary sig over an arbitrary msg
(define (w-verify)
  (near/return_str (to-string (near/p256_verify (hex-decode (default (near/json_get_str "sig") "")) (hex-decode (default (near/json_get_str "msg") "")) (hex-decode (default (near/storage_get "w:pk33") ""))))))

;; owner money path: nonce gate → verify sig over "npw-lisp-v1:<nonce>:<amt>"
;; → persist nonce → ledger += amt → transfer amt to caller
(define (w-execute-signed)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/p256_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (near/sha256 (str-cat "npw-lisp-v1:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "amt") "")))
                 (hex-decode (default (near/storage_get "w:pk33") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "sp:total" (to-string (+ (str->num (default (near/storage_get "sp:total") "0")) (str->num (default (near/json_get_str "amt") "0")))))
            (near/transfer (near/predecessor_account_id) (str->num (default (near/json_get_str "amt") "0")))
            (near/return_str "ok"))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

;; owner registers an ed25519 session key (passkey-gated, nonce-gated)
(define (w-add-session)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/p256_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (near/sha256 (str-cat "npw-lisp-a:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "sess") "")))
                 (hex-decode (default (near/storage_get "w:pk33") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "w:sk" (default (near/json_get_str "sess") ""))
            (near/return_str (default (near/storage_get "w:sk") "")))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

;; session money path: ed25519 sig over ASCII "npw-lisp-s:<nonce>:<amt>"
(define (w-execute-session)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/ed25519_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (str-cat "npw-lisp-s:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "amt") ""))
                 (hex-decode (default (near/storage_get "w:sk") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "sp:total" (to-string (+ (str->num (default (near/storage_get "sp:total") "0")) (str->num (default (near/json_get_str "amt") "0")))))
            (near/transfer (near/predecessor_account_id) (str->num (default (near/json_get_str "amt") "0")))
            (near/return_str "ok"))
          (near/return_str "bad session sig"))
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
            (near/return_str "removed"))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

(export "w_init" w-init)
(export "w_public_key" w-public-key)
(export "w_spent" w-spent)
(export "w_nonce" w-nonce)
(export "w_session_key" w-session-key)
(export "w_verify" w-verify)
(export "w_execute_signed" w-execute-signed)
(export "w_add_session" w-add-session)
(export "w_execute_session" w-execute-session)
(export "w_rm_session" w-rm-session)

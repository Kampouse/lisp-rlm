;; passkey wallet probe v2 — testnet
;; storage: near/storage_set/get (string path, flush-at-export); near/kv is INT-ONLY (8B tagged).
;; buffer rule: no string predicates on let-bound buffers; nested single-expression forms.
;;
;; Money path v2: the signature covers the FULL spend request —
;;   msg = "npw-lisp-v1:<nonce>:<amt>"  →  sha256  →  32B p256 digest
;; amt comes from the signed message set (json args must match it), and the
;; contract enforces strict nonce+1 over w:nonce, so a captured sig cannot
;; replay and a valid sig cannot be re-aimed at a different amount.

(define (w-init)
  (if (str= (default (near/json_get_str "public_key") "") "")
      (near/return_str "missing:public_key")
      (begin
        (near/storage_set "w:pk" (default (near/json_get_str "public_key") ""))
        (near/return_str (default (near/storage_get "w:pk") "")))))

(define (w-public-key)
  (near/return_str (default (near/storage_get "w:pk") "")))

(define (w-spent)
  (near/return_str (default (near/storage_get "sp:total") "0")))

(define (w-nonce)
  (near/return_str (default (near/storage_get "w:nonce") "0")))

;; read-only: "1"/"0" — verify an arbitrary sig over an arbitrary msg
(define (w-verify)
  (near/return_str (to-string (near/p256_verify (hex-decode (default (near/json_get_str "sig") "")) (hex-decode (default (near/json_get_str "msg") "")) (hex-decode (default (near/storage_get "w:pk") ""))))))

;; money path: nonce gate → verify sig over "npw-lisp-v1:<nonce>:<amt>"
;; → persist nonce → ledger += amt → transfer amt to caller
(define (w-execute-signed)
  (if (= (str->num (default (near/json_get_str "nonce") "0"))
         (+ 1 (str->num (default (near/storage_get "w:nonce") "0"))))
      (if (= 1 (near/p256_verify
                 (hex-decode (default (near/json_get_str "sig") ""))
                 (near/sha256 (str-cat "npw-lisp-v1:" (default (near/json_get_str "nonce") "") ":" (default (near/json_get_str "amt") "")))
                 (hex-decode (default (near/storage_get "w:pk") ""))))
          (begin
            (near/storage_set "w:nonce" (default (near/json_get_str "nonce") ""))
            (near/storage_set "sp:total" (to-string (+ (str->num (default (near/storage_get "sp:total") "0")) (str->num (default (near/json_get_str "amt") "0")))))
            (near/transfer (near/predecessor_account_id) (str->num (default (near/json_get_str "amt") "0")))
            (near/return_str "ok"))
          (near/return_str "bad sig"))
      (near/return_str "bad nonce")))

(export "w_init" w-init)
(export "w_public_key" w-public-key)
(export "w_spent" w-spent)
(export "w_nonce" w-nonce)
(export "w_verify" w-verify)
(export "w_execute_signed" w-execute-signed)

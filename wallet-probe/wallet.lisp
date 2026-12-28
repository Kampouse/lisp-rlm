;; passkey wallet probe — testnet
;; storage: near/storage_set/get (string path, flush-at-export); near/kv is INT-ONLY (8B tagged).
;; buffer rule: no string predicates on let-bound buffers; nested single-expression forms.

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

;; read-only: "1"/"0"
(define (w-verify)
  (near/return_str (to-string (near/p256_verify (hex-decode (default (near/json_get_str "sig") "")) (hex-decode (default (near/json_get_str "msg") "")) (hex-decode (default (near/storage_get "w:pk") ""))))))

;; money path: verify -> spend ledger -> transfer to caller
(define (w-execute-signed)
  (if (= 1 (near/p256_verify (hex-decode (default (near/json_get_str "sig") "")) (hex-decode (default (near/json_get_str "msg") "")) (hex-decode (default (near/storage_get "w:pk") ""))))
      (begin
        (near/storage_set "sp:total" (to-string (+ (str->num (default (near/storage_get "sp:total") "0")) (str->num (default (near/json_get_str "amt") "0")))))
        (near/transfer (near/predecessor_account_id) (str->num (default (near/json_get_str "amt") "0")))
        (near/return_str "ok"))
      (near/return_str "bad sig")))

(export "w_init" w-init)
(export "w_public_key" w-public-key)
(export "w_spent" w-spent)
(export "w_verify" w-verify)
(export "w_execute_signed" w-execute-signed)

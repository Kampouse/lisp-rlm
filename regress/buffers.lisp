;; emitter buffer regression tests (hex/base64 runtime-heap + kv int guard)

(define (hcat)
  (near/return_str (str-cat (hex-encode (hex-decode "aabbcc")) "/" (hex-encode (hex-decode "dd")))))

(define (hlet)
  (let ((a (hex-encode (hex-decode "1122"))))
    (let ((b (hex-encode (hex-decode "3344"))))
      (near/return_str (str-cat a "|" b)))))

(define (b64d)
  (near/return_str (hex-encode (base64-decode "YWJj"))))

(define (kvi)
  (begin
    (near/kv "t" "n" 7)
    (near/return_str (to-string (near/kv-get "t" "n")))))

(define (kvstr)
  (begin
    (near/kv "t" "k" "v")
    (near/return_str "stored")))

(define (srep)
  (near/return_str (str-repeat "ab" 3)))

(define (srep0)
  (near/return_str (str-cat "[" (str-repeat "xy" 0) "]")))

(define (sbig)
  ;; 100-char literal x 50 = 5000 bytes > the old static 4096 reserve
  (near/return_str (str-repeat "0123456789012345678901234567890123456789012345678901234567890123456789012345678901234567890123456789" 50)))

(define (vok)
  ;; GOOD vector: sig 64B / msg 32B / pk 33B → 1
  (near/return_str (to-string (near/p256_verify
    (hex-decode "525fff7358c407048d60035d91b086c214c3182a7bae63a2b8e111c790bdc0ac065391a15949423fc7f642e331c4deb12b637c34976033e81fde4939f871d25b")
    (hex-decode "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
    (hex-decode "031f0cec173fd7b067dd4f451b594e1e6cb1c37692e5075337b067e52138dd307e")))))

(define (vshortpk)
  ;; pk 32B → host used to TRAP; now fail-closed 0
  (near/return_str (to-string (near/p256_verify
    (hex-decode "525fff7358c407048d60035d91b086c214c3182a7bae63a2b8e111c790bdc0ac065391a15949423fc7f642e331c4deb12b637c34976033e81fde4939f871d25b")
    (hex-decode "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
    (hex-decode "031f0cec173fd7b067dd4f451b594e1e6cb1c37692e5075337b067e52138dd307")))))

(define (vshortsig)
  ;; sig 63B → host used to TRAP; now fail-closed 0
  (near/return_str (to-string (near/p256_verify
    (hex-decode "525fff7358c407048d60035d91b086c214c3182a7bae63a2b8e111c790bdc0ac065391a15949423fc7f642e331c4deb12b637c34976033e81fde4939f871d25")
    (hex-decode "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
    (hex-decode "031f0cec173fd7b067dd4f451b594e1e6cb1c37692e5075337b067e52138dd307e")))))

;; ed25519 guard regress: real nearcore host ABORTS on sig!=64B/pk!=32B
;; (mock host returns 0 — does not reproduce the abort); emitter now
;; pre-validates and yields 0. sig64a = 64 ASCII 'a' bytes, sig63a = 63.
(define (eok)
  (near/return_str (to-string (near/ed25519_verify
    (hex-decode "52712b60c9a9a4f59a0bca911bf7e8b4e2a2476ee4adf5e5bb8e9b1c8f57fd2b1a3d5ea41fe2ea6dbb7d6f7d21b74a0a67f47cf3b94308d3cf7ffbcad2e5e0c")
    "npw-lisp-s:1:1"
    (hex-decode "d901e30b08b7ab856859d7e2546d1dccf05b263a8ddb6ac4eebdc9bf6d630f6b")))))
(define (eshortpk)
  (near/return_str (to-string (near/ed25519_verify
    (hex-decode "52712b60c9a9a4f59a0bca911bf7e8b4e2a2476ee4adf5e5bb8e9b1c8f57fd2b1a3d5ea41fe2ea6dbb7d6f7d21b74a0a67f47cf3b94308d3cf7ffbcad2e5e0c")
    "npw-lisp-s:1:1"
    (hex-decode "d901e30b08b7ab856859d7e2546d1dccf05b263a8ddb6ac4eebdc9bf6d630f")))))
(define (eshortsig)
  (near/return_str (to-string (near/ed25519_verify
    (hex-decode "52712b60c9a9a4f59a0bca911bf7e8b4e2a2476ee4adf5e5bb8e9b1c8f57fd2b1a3d5ea41fe2ea6dbb7d6f7d21b74a0a67f47cf3b94308d3cf7ffbcad2e5e0")
    "npw-lisp-s:1:1"
    (hex-decode "d901e30b08b7ab856859d7e2546d1dccf05b263a8ddb6ac4eebdc9bf6d630f6b")))))

(export "hcat" hcat)
(export "hlet" hlet)
(export "b64d" b64d)
(export "kvi" kvi)
(export "kvstr" kvstr)
(export "srep" srep)
(export "srep0" srep0)
(export "sbig" sbig)
(export "vok" vok)
(export "vshortpk" vshortpk)
(export "vshortsig" vshortsig)
(export "eok" eok)
(export "eshortpk" eshortpk)
(export "eshortsig" eshortsig)

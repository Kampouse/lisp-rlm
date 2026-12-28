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

(export "hcat" hcat)
(export "hlet" hlet)
(export "b64d" b64d)
(export "kvi" kvi)
(export "kvstr" kvstr)
(export "srep" srep)
(export "srep0" srep0)
(export "sbig" sbig)

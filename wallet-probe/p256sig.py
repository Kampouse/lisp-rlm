#!/usr/bin/env python3
"""Pure-python P-256 ECDSA signer (no deps): sha256 digest, deterministic k, low-s.

Recovered from the v5 battery arc (noble 2.x output is NOT plain r||s-over-digest —
this signer's output verifies against the on-chain near/p256_verify host fn).

Usage:
  p256sig.py sign <priv_hex> <message>          -> 128-char hex sig (r||s)
  p256sig.py pub  <priv_hex>                    -> 66-char hex compressed pubkey
  p256sig.py b58 <priv_hex>                     -> p256:<base58 compressed pub>
  p256sig.py gen <out_json>                     -> fresh keypair JSON {priv, pk_b58, pk33_hex}
"""
import hashlib, json, sys, os

p = 0xffffffff00000001000000000000000000000000ffffffffffffffffffffffff
a = -3 % p
n = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551
G = (0x6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296,
     0x4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5)

def inv(x, m): return pow(x, m - 2, m)

def padd(P, Q):
    if P is None: return Q
    if Q is None: return P
    if P[0] == Q[0] and (P[1] + Q[1]) % p == 0: return None
    lam = ((3 * P[0] * P[0] + a) * inv(2 * P[1], p) if P == Q
           else (Q[1] - P[1]) * inv((Q[0] - P[0]) % p, p)) % p
    x = (lam * lam - P[0] - Q[0]) % p
    return (x, (lam * (P[0] - x) - P[1]) % p)

def pmul(k, P):
    R = None; k %= n
    while k:
        if k & 1: R = padd(R, P)
        P = padd(P, P); k >>= 1
    return R

def pub33(priv_int):
    pub = pmul(priv_int, G)
    prefix = 0x03 if pub[1] & 1 else 0x02
    return bytes([prefix]) + pub[0].to_bytes(32, 'big')

B58 = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'
def b58(data):
    num = int.from_bytes(data, 'big')
    out = ''
    while num:
        num, r = divmod(num, 58)
        out = B58[r] + out
    for byte in data:
        if byte: break
        out = '1' + out
    return out

def sign(priv_hex, msg):
    d = int(priv_hex, 16)
    pub = pmul(d, G)
    z = int.from_bytes(hashlib.sha256(msg.encode()).digest(), 'big')
    k = int.from_bytes(hashlib.sha256(hashlib.sha256(msg.encode()).digest()
                                      + d.to_bytes(32, 'big')).digest(), 'big') % n
    R = pmul(k, G); r = R[0] % n
    s = inv(k, n) * (z + r * d) % n
    if s > n // 2: s = n - s
    sig = r.to_bytes(32, 'big') + s.to_bytes(32, 'big')
    # self-check
    w = inv(s, n)
    pt = padd(pmul(z * w % n, G), pmul(r * w % n, pub))
    assert pt is not None and pt[0] % n == r, 'self-verify failed'
    return sig.hex()

def main():
    cmd = sys.argv[1]
    if cmd == 'sign':
        print(sign(sys.argv[2], sys.argv[3]))
    elif cmd == 'pub':
        print(pub33(int(sys.argv[2], 16)).hex())
    elif cmd == 'b58':
        print('p256:' + b58(pub33(int(sys.argv[2], 16))))
    elif cmd == 'gen':
        priv = os.urandom(32).hex()
        out = {'priv': priv, 'pk_b58': 'p256:' + b58(pub33(int(priv, 16))),
               'pk33_hex': pub33(int(priv, 16)).hex()}
        with open(sys.argv[2], 'w') as f: json.dump(out, f, indent=1)
        os.chmod(sys.argv[2], 0o600)
        print('owner key written:', sys.argv[2], '| pub:', out['pk_b58'][:18] + '…')

if __name__ == '__main__':
    main()

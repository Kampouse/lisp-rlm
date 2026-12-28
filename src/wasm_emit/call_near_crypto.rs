use super::*;

fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    let s = s.as_bytes();
    if s.len() % 2 != 0 {
        return Err("hex string has odd length".into());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for i in (0..s.len()).step_by(2) {
        let hi = hex_nibble(s[i])?;
        let lo = hex_nibble(s[i + 1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex char: {}", b as char)),
    }
}

impl WasmEmitter {
    // ── generic hex⇄binary bridges for the NEAR BLS host ABI ──────────
    // NEAR's bls12381_* hosts speak BINARY (uncompressed points + sign
    // bytes); the TS surface speaks hex strings. These bridges make the
    // wire NEAR-native while keeping fixtures readable.
    //
    /// Bump RUNTIME_HEAP_PTR (mem@56) by `pad` bytes; leaves the new block
    /// base (i64 ptr) on the stack. Use for register→heap string reads so
    /// results are stable across later TEMP_MEM users (sha256/keccak256
    /// aliasing bug class, found by the NTT VAA verifier 2026-10-05).
    fn emit_heap_bump(&mut self, pad: i64) -> Vec<Instruction<'static>> {
        let dst = self.local_idx("__heap_dst");
        let mut v = Vec::new();
        v.push(Instruction::I32Const(56));
        v.push(Instruction::I64Load(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalSet(dst));
        v.push(Instruction::I32Const(56));
        v.push(Instruction::LocalGet(dst));
        v.push(Instruction::I64Const(pad));
        v.push(Instruction::I64Add);
        v.push(Instruction::I64Store(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalGet(dst));
        v
    }

    /// hex string in locals (len_l: i64, ptr_l: i64) → fresh runtime-heap
    /// binary buffer; sets bin_len_l and bin_ptr_l. RUNTIME_HEAP_PTR bump
    /// convention (offset 56), same as the sha256 hex encode.
    fn emit_hex_decode_to_heap(
        &mut self,
        len_l: u32,
        ptr_l: u32,
        bin_len_l: u32,
        bin_ptr_l: u32,
    ) -> Vec<Instruction<'static>> {
        let mut v = Vec::new();
        let i = self.local_idx_i32("__hxdi");
        let c0 = self.local_idx_i32("__hxdc0");
        let c1 = self.local_idx_i32("__hxdc1");
        let nib = self.local_idx_i32("__hxdn");
        let ma = wasm_encoder::MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        };
        // dst = heap_bump(len/2)
        v.push(Instruction::I32Const(56));
        v.push(Instruction::I64Load(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalSet(bin_ptr_l));
        v.push(Instruction::I32Const(56));
        v.push(Instruction::LocalGet(bin_ptr_l));
        v.push(Instruction::I64Const(64));
        v.push(Instruction::I64Add);
        v.push(Instruction::I64Store(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        // bin_len = len/2
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Const(1));
        v.push(Instruction::I64ShrU);
        v.push(Instruction::LocalSet(bin_len_l));
        // for (i = 0; i < len/2; i++)
        v.push(Instruction::I32Const(0));
        v.push(Instruction::LocalSet(i));
        v.push(Instruction::Block(BlockType::Empty));
        v.push(Instruction::Loop(BlockType::Empty));
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::LocalGet(bin_len_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I32GeS);
        v.push(Instruction::I32Eqz);
        v.push(Instruction::If(BlockType::Empty));
        // c0 = ptr[2i] → nibble
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Const(2));
        v.push(Instruction::I32Mul);
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Load8U(ma.clone()));
        v.push(Instruction::LocalSet(c0));
        v.push(Instruction::LocalGet(c0));
        v.extend(Self::emit_ascii_to_nibble(nib));
        v.push(Instruction::LocalSet(c0));
        // c1 = ptr[2i+1] → nibble
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Const(2));
        v.push(Instruction::I32Mul);
        v.push(Instruction::I32Const(1));
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Load8U(ma.clone()));
        v.push(Instruction::LocalSet(c1));
        v.push(Instruction::LocalGet(c1));
        v.extend(Self::emit_ascii_to_nibble(nib));
        v.push(Instruction::LocalSet(c1));
        // dst[i] = c0*16 + c1
        v.push(Instruction::LocalGet(bin_ptr_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalGet(c0));
        v.push(Instruction::I32Const(4));
        v.push(Instruction::I32Shl);
        v.push(Instruction::LocalGet(c1));
        v.push(Instruction::I32Or);
        v.push(Instruction::I32Store8(ma.clone()));
        // i++
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Const(1));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalSet(i));
        v.push(Instruction::Br(1));
        v.push(Instruction::End); // if
        v.push(Instruction::End); // loop
        v.push(Instruction::End); // block
        v
    }

    /// ascii hex char on stack → nibble (0..15). Scratch local nib_l.
    fn emit_ascii_to_nibble(nib_l: u32) -> Vec<Instruction<'static>> {
        let mut v = Vec::new();
        v.push(Instruction::LocalSet(nib_l));
        v.push(Instruction::LocalGet(nib_l));
        v.push(Instruction::I32Const(97)); // 'a'
        v.push(Instruction::I32GeS);
        v.push(Instruction::If(wasm_encoder::BlockType::Result(
            wasm_encoder::ValType::I32,
        )));
        v.push(Instruction::LocalGet(nib_l));
        v.push(Instruction::I32Const(87));
        v.push(Instruction::I32Sub);
        v.push(Instruction::Else);
        v.push(Instruction::LocalGet(nib_l));
        v.push(Instruction::I32Const(65)); // 'A'
        v.push(Instruction::I32GeS);
        v.push(Instruction::If(wasm_encoder::BlockType::Result(
            wasm_encoder::ValType::I32,
        )));
        v.push(Instruction::LocalGet(nib_l));
        v.push(Instruction::I32Const(55));
        v.push(Instruction::I32Sub);
        v.push(Instruction::Else);
        v.push(Instruction::LocalGet(nib_l));
        v.push(Instruction::I32Const(48)); // '0'
        v.push(Instruction::I32Sub);
        v.push(Instruction::End);
        v.push(Instruction::End);
        v
    }

    /// binary in locals (len_l, ptr_l) → tagged hex string on stack.
    fn emit_hex_encode_to_str(&mut self, len_l: u32, ptr_l: u32) -> Vec<Instruction<'static>> {
        let mut v = Vec::new();
        let i = self.local_idx_i32("__hxei");
        let d = self.local_idx_i32("__hxed");
        let ma = wasm_encoder::MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        };
        // dst = heap_bump(2*len + 1)  (bump by 64 keeps alignment padding)
        let dst = self.local_idx("__hxedst");
        v.push(Instruction::I32Const(56));
        v.push(Instruction::I64Load(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::LocalSet(dst));
        v.push(Instruction::I32Const(56));
        v.push(Instruction::LocalGet(dst));
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Const(2));
        v.push(Instruction::I64Mul);
        v.push(Instruction::I64Const(64));
        v.push(Instruction::I64Add);
        v.push(Instruction::I64Add);
        v.push(Instruction::I64Store(wasm_encoder::MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }));
        v.push(Instruction::I32Const(0));
        v.push(Instruction::LocalSet(i));
        v.push(Instruction::Block(BlockType::Empty));
        v.push(Instruction::Loop(BlockType::Empty));
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::I32GeS);
        v.push(Instruction::I32Eqz);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Load8U(ma.clone()));
        v.push(Instruction::I32Const(4));
        v.push(Instruction::I32ShrU);
        v.extend(Self::hex_digit_store(dst, i, d, 0, &ma));
        v.push(Instruction::LocalGet(ptr_l));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Load8U(ma.clone()));
        v.push(Instruction::I32Const(15));
        v.push(Instruction::I32And);
        v.extend(Self::hex_digit_store(dst, i, d, 1, &ma));
        v.push(Instruction::LocalGet(i));
        v.push(Instruction::I32Const(1));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalSet(i));
        v.push(Instruction::Br(1));
        v.push(Instruction::End);
        v.push(Instruction::End);
        v.push(Instruction::End);
        // tag (2*len << 32 | dst)
        v.push(Instruction::LocalGet(len_l));
        v.push(Instruction::I64Const(2));
        v.push(Instruction::I64Mul);
        v.push(Instruction::I64Const(32));
        v.push(Instruction::I64Shl);
        v.push(Instruction::LocalGet(dst));
        v.push(Instruction::I64Or);
        v.extend(self.emit_tag_str());
        v
    }

    /// Nibble (0..15) is on the wasm stack. Convert to an ASCII hex digit
    /// and store it at heap_base + i*2 + byte_off. Scratch local d_l is
    /// reused for the digit computation. Used by sha256-hash hex encoding.
    fn hex_digit_store(
        heap_base: u32,
        i_l: u32,
        d_l: u32,
        byte_off: i32,
        ma: &wasm_encoder::MemArg,
    ) -> Vec<Instruction<'static>> {
        let mut v = Vec::new();
        // d = nibble; d <= 9 ? '0'+d : 'a'+d-10  (48 + d + (d>9 ? 39 : 0))
        v.push(Instruction::LocalSet(d_l));
        v.push(Instruction::LocalGet(d_l));
        v.push(Instruction::I32Const(9));
        v.push(Instruction::I32GtU);
        v.push(Instruction::If(BlockType::Empty));
        v.push(Instruction::LocalGet(d_l));
        v.push(Instruction::I32Const(48 + 39));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalSet(d_l));
        v.push(Instruction::Else);
        v.push(Instruction::LocalGet(d_l));
        v.push(Instruction::I32Const(48));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalSet(d_l));
        v.push(Instruction::End);
        // store8(heap_base + i*2 + off, d)
        v.push(Instruction::LocalGet(heap_base));
        v.push(Instruction::I32WrapI64);
        v.push(Instruction::LocalGet(i_l));
        v.push(Instruction::I32Const(2));
        v.push(Instruction::I32Mul);
        v.push(Instruction::I32Add);
        v.push(Instruction::I32Const(byte_off));
        v.push(Instruction::I32Add);
        v.push(Instruction::LocalGet(d_l));
        v.push(Instruction::I32Store8(ma.clone()));
        v
    }

    pub(crate) fn call_near_crypto(
        &mut self,
        op: &str,
        a: &[LispVal],
    ) -> Result<Vec<Instruction<'static>>, String> {
        match op {
            "near/sha256" => {
                if a.len() != 1 {
                    return Err("near/sha256: need 1 args (msg)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // Untag string: extract len and ptr
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // data_len
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // data_ptr
                v.push(Instruction::I64Const(0)); // register_id=0
                v.push(Self::host_call(21)); // sha256
                                             // read_register(0, heap) — heap-backed result (stable)
                let hp = self.local_idx("__sha_hp");
                v.extend(self.emit_heap_bump(64));
                v.push(Instruction::LocalSet(hp));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(hp));
                v.push(Self::host_call(0));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hp));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "near/keccak256" => {
                if a.len() != 1 {
                    return Err("near/keccak256: need 1 args (msg)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // Untag string: extract len and ptr
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // data_len
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // data_ptr
                v.push(Instruction::I64Const(0)); // register_id=0
                v.push(Self::host_call(22)); // keccak256
                                             // read_register(0, heap) — heap-backed result (stable)
                let hp = self.local_idx("__k256_hp");
                v.extend(self.emit_heap_bump(64));
                v.push(Instruction::LocalSet(hp));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(hp));
                v.push(Self::host_call(0));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hp));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "near/ed25519_verify" => {
                if a.len() != 3 {
                    return Err("near/ed25519_verify: need 3 args (sig, msg, pk)".into());
                }
                // (near/ed25519_verify signature message public_key) → bool
                // All three args are byte strings (tagged Str)
                // NEAR host: ed25519_verify(sig_len, sig_ptr, msg_len, msg_ptr, pk_len, pk_ptr) → u64 — idx 24
                // ⚠ On real nearcore the host ABORTS the whole call with
                // "ED25519 signature verification error: invalid public key
                // length" when sig != 64 B or pk != 32 B (the mock host returns
                // 0 — it does NOT reproduce the abort). Fail closed: pre-validate
                // and yield tagged 0 as this subexpression's value.
                let sig = self.expr(&a[0])?;
                let msg = self.expr(&a[1])?;
                let pk = self.expr(&a[2])?;
                let sig_i = self.local_idx("__ed_sig");
                let msg_i = self.local_idx("__ed_msg");
                let pk_i = self.local_idx("__ed_pk");
                let mut v = Vec::new();
                // Evaluate each arg exactly once, save raw (len<<32)|ptr
                v.extend(sig);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(sig_i));
                v.extend(msg);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(msg_i));
                v.extend(pk);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(pk_i));
                // Block($done: result i64) — guard yields tagged 0 as the VALUE,
                // so callers like `(if (= 1 (near/ed25519_verify …)))` keep working.
                v.push(Instruction::Block(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Ne);
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Ne);
                v.push(Instruction::I32Or);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Br(1)); // to $done end, carrying tagged 0
                v.push(Instruction::End);
                // sig (param0, param1)
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // sig_len
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // sig_ptr
                                                    // msg (param2, param3)
                v.push(Instruction::LocalGet(msg_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // msg_len
                v.push(Instruction::LocalGet(msg_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // msg_ptr
                                                    // pk (param4, param5)
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // pk_len
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // pk_ptr
                v.push(Self::host_call(24)); // ed25519_verify — returns u64 directly (1=valid, 0=invalid)
                                             // Tag result as Num
                v.extend(self.emit_tag_num());
                v.push(Instruction::End); // $done — one tagged i64 on stack
                Ok(v)
            }
            "schnorr-verify" => {
                // (schnorr-verify pk_bytes sig_bytes msg_bytes) -> int (1/0)
                // BIP-340 via WASI-resolved import: schnorr_verify_bip340(pk_ptr, sig_ptr, msg_ptr, msg_len) -> i32
                // Local: near_mock.rs resolves to builtin_schnorr.rs. On-chain: linker stitches WASM.
                //
                // Compile-time footgun guard (Sep 29): these builtins take RAW
                // BYTES (the import reads ptr+len). A hex string literal here is
                // read as ASCII garbage and silently returns 0 in ~250 instrs —
                // indistinguishable from a real invalid signature. Hex-key-shaped
                // literals are rejected loudly instead.
                for (i, arg) in a.iter().enumerate() {
                    if let LispVal::Str(s) = arg {
                        // pk = 64 hex chars (32 bytes), sig = 128 hex chars (64 bytes)
                        let want = if i == 0 { 64 } else { 128 };
                        if s.len() == want && hex_decode(s).is_ok() {
                            return Err(format!(
                                "schnorr-verify arg {i} looks like a hex string literal — \
                                 these builtins take RAW BYTES. Wrap it: (hex-decode \"...\"). \
                                 For compile-time hex constants use near/schnorr_verify instead."
                            ));
                        }
                    }
                }
                let pk = self.expr(&a[0])?;
                let sig = self.expr(&a[1])?;
                let msg = self.expr(&a[2])?;
                let wasm_idx = self.need_wasm_import(
                    "schnorr_verify_bip340",
                    vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                    vec![ValType::I32],
                );
                let mut v = Vec::new();
                // pk_ptr (untag Str -> raw pointer)
                v.extend(pk.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // sig_ptr
                v.extend(sig.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // msg_ptr
                v.extend(msg.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // msg_len (upper 32 bits of tagged Str = length)
                v.extend(msg);
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I32WrapI64);
                // Call stitched WASM schnorr
                v.push(Self::wasm_import_call(wasm_idx));
                // Result: i32 (1=valid, 0=invalid) -> tag as Num
                v.push(Instruction::I64ExtendI32S);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "sha256-hash" => {
                // (sha256-hash input_str) -> 32-byte hash string
                // WASM import: sha256_hash(input_ptr: i32, input_len: i32, output_ptr: i32)
                // Writes 32 bytes to output_ptr
                let input = self.expr(&a[0])?;
                let wasm_idx = self.need_wasm_import(
                    "sha256_hash",
                    vec![ValType::I32, ValType::I32, ValType::I32],
                    vec![], // no return value
                );
                let mut v = Vec::new();
                // input_ptr
                v.extend(input.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // input_len (upper 32 bits of tagged Str)
                v.extend(input.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I32WrapI64);
                // output_ptr: use TEMP_MEM area
                v.push(Instruction::I64Const(TEMP_MEM));
                v.push(Instruction::I32WrapI64);
                // Call sha256_hash — 32 raw bytes now at TEMP_MEM
                v.push(Self::wasm_import_call(wasm_idx));

                // HEX-ENCODE into a fresh heap string (64 chars).
                // (2026-09-01, HTLC bug #12 root cause): the old path
                // returned a tagged Str aliasing the fixed TEMP_MEM
                // scratch — two live digests overwrote each other — and
                // RAW binary bytes embedded via json-set derailed
                // __json_set's structural scanner whenever the digest
                // contained { } " \ , : (silent fresh-object fallback =
                // total record loss on the next chained set). Hex is
                // scanner-safe, storage-safe, display-safe, and matches
                // the HTLC convention (hashlocks are hex digests).
                let hx_i = self.local_idx_i32("__hx_i");
                let hx_d = self.local_idx_i32("__hx_d");
                let hx_b = self.local_idx_i32("__hx_b");
                let hx_old = self.local_idx("__hx_old");
                let ma1 = wasm_encoder::MemArg {
                    offset: 0,
                    align: 0,
                    memory_index: 0,
                };
                // hx_old = heap_bump(64)
                v.push(Instruction::I32Const(56)); // RUNTIME_HEAP_PTR addr
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalSet(hx_old));
                v.push(Instruction::I32Const(56));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                // i = 0
                v.push(Instruction::I32Const(0));
                v.push(Instruction::LocalSet(hx_i));
                v.push(Instruction::Block(BlockType::Empty));
                v.push(Instruction::Loop(BlockType::Empty));
                // if i >= 32 → done
                v.push(Instruction::LocalGet(hx_i));
                v.push(Instruction::I32Const(32));
                v.push(Instruction::I32GeS);
                v.push(Instruction::I32Eqz);
                v.push(Instruction::If(BlockType::Empty));
                // b = TEMP_MEM[i] (kept in its own local — the digit
                // scratch hx_d is clobbered by hex_digit_store itself)
                v.push(Instruction::I32Const(TEMP_MEM as i32));
                v.push(Instruction::LocalGet(hx_i));
                v.push(Instruction::I32Add);
                v.push(Instruction::I32Load8U(ma1.clone()));
                v.push(Instruction::LocalSet(hx_b));
                // hi nibble → hex digit at old + i*2
                v.push(Instruction::LocalGet(hx_b));
                v.push(Instruction::I32Const(4));
                v.push(Instruction::I32ShrU);
                v.extend(Self::hex_digit_store(hx_old, hx_i, hx_d, 0, &ma1));
                // lo nibble → hex digit at old + i*2 + 1
                v.push(Instruction::LocalGet(hx_b));
                v.push(Instruction::I32Const(15));
                v.push(Instruction::I32And);
                v.extend(Self::hex_digit_store(hx_old, hx_i, hx_d, 1, &ma1));
                // i++; continue
                v.push(Instruction::LocalGet(hx_i));
                v.push(Instruction::I32Const(1));
                v.push(Instruction::I32Add);
                v.push(Instruction::LocalSet(hx_i));
                v.push(Instruction::Br(1));
                v.push(Instruction::End); // if
                v.push(Instruction::End); // loop
                v.push(Instruction::End); // block
                                          // tagged Str: (64 << 32) | hx_old
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "schnorr-sign" => {
                // (schnorr-sign sk_bytes msg_bytes aux_bytes) -> 64-byte sig string (r||s)
                // or "" on failure (zero sig: sk=0 / degenerate nonce).
                // Byte-string return matches schnorr-verify's byte inputs —
                // canonical internal representation (registrar TS convention:
                // schnorrVerify(hexDecode(pk), hexDecode(sig), hexDecode(id))).
                // BIP-340 via stitched WASM import:
                //   schnorr_sign_bip340(sk_ptr, msg_ptr, aux_ptr, out_ptr) -> i32
                // Writes 64 raw bytes to out_ptr; returns 1 ok / 0 fail.
                if a.len() != 3 {
                    return Err("schnorr-sign: need 3 args (sk, msg, aux)".into());
                }
                // Compile-time footgun guard (Sep 29): sk must be RAW BYTES.
                // A 64-hex-char literal is read as 64 ASCII bytes -> import
                // try_into([u8;32]) fails -> zero sig, silent garbage downstream.
                // msg/aux stay unguarded: plain-text messages are legitimate.
                if let LispVal::Str(s) = &a[0] {
                    if s.len() == 64 && hex_decode(s).is_ok() {
                        return Err(
                            "schnorr-sign: sk looks like a hex string literal — this builtin \
                             takes RAW BYTES. Wrap it: (schnorr-sign (hex-decode \"...\") msg aux)"
                                .into(),
                        );
                    }
                }
                let sk = self.expr(&a[0])?;
                let msg = self.expr(&a[1])?;
                let aux = self.expr(&a[2])?;
                let wasm_idx = self.need_wasm_import(
                    "schnorr_sign_bip340",
                    vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                    vec![ValType::I32],
                );
                let mut v = Vec::new();
                // sk_ptr (untag Str -> raw pointer) — 32 bytes expected
                v.extend(sk.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // msg_ptr
                v.extend(msg.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // aux_ptr
                v.extend(aux.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // out_ptr: fresh runtime-heap buffer (64 bytes) — NOT TEMP_MEM:
                // a live sig in the scratch area would be clobbered by the next
                // op that uses it (same aliasing class as the sha256 HTLC bug).
                let hx_old = self.local_idx("__hx_old");
                v.push(Instruction::I32Const(56)); // RUNTIME_HEAP_PTR addr
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalSet(hx_old));
                v.push(Instruction::I32Const(56));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                // out_ptr arg: i32 view of the buffer address
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I32WrapI64);
                // Call — 64 raw bytes now at the heap buffer
                v.push(Self::wasm_import_call(wasm_idx));
                v.push(Instruction::Drop);
                // tagged Str: (64 << 32) | buffer
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "schnorr-pubkey" => {
                // (schnorr-pubkey sk_bytes) -> 32-byte x-only public key string
                // (or "" on failure: sk=0). BIP-340: pk = x-coord of d·G.
                // Import: schnorr_pubkey_bip340(sk_ptr, out_ptr) -> i32.
                if a.len() != 1 {
                    return Err("schnorr-pubkey: need 1 arg (sk)".into());
                }
                let sk = self.expr(&a[0])?;
                let wasm_idx = self.need_wasm_import(
                    "schnorr_pubkey_bip340",
                    vec![ValType::I32, ValType::I32],
                    vec![ValType::I32],
                );
                let mut v = Vec::new();
                // sk_ptr (untag Str -> raw pointer) — 32 bytes expected
                v.extend(sk.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // out_ptr: fresh runtime-heap buffer (32 bytes)
                let hx_old = self.local_idx("__hx_old");
                v.push(Instruction::I32Const(56)); // RUNTIME_HEAP_PTR addr
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalSet(hx_old));
                v.push(Instruction::I32Const(56));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I32WrapI64);
                v.push(Self::wasm_import_call(wasm_idx));
                v.push(Instruction::Drop);
                // tagged Str: (32 << 32) | buffer
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "schnorr-sign-pk" => {
                // (schnorr-sign-pk sk_bytes pk33_bytes msg_bytes aux_bytes) -> 64-byte sig
                // BIP-340 with a CACHED pubkey: skips the internal P=d·G mult. pk33 =
                // 33-byte SEC1 (0x02/0x03 prefix carries the y-parity that picks d').
                // Import: schnorr_sign_bip340_pk(sk, pk33, msg, aux, out) -> i32.
                if a.len() != 4 {
                    return Err("schnorr-sign-pk: need 4 args (sk, pk33, msg, aux)".into());
                }
                let sk = self.expr(&a[0])?;
                let pk33 = self.expr(&a[1])?;
                let msg = self.expr(&a[2])?;
                let aux = self.expr(&a[3])?;
                let wasm_idx = self.need_wasm_import(
                    "schnorr_sign_bip340_pk",
                    vec![ValType::I32; 5],
                    vec![ValType::I32],
                );
                let mut v = Vec::new();
                // sk_ptr
                v.extend(sk);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // pk33_ptr
                v.extend(pk33);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // msg_ptr
                v.extend(msg);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // aux_ptr
                v.extend(aux);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                // out_ptr: fresh runtime-heap buffer (64 bytes) — same aliasing rule as
                // schnorr-sign (never TEMP_MEM: scratch clobber).
                let hx_old = self.local_idx("__hx_old");
                v.push(Instruction::I32Const(56));
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalSet(hx_old));
                v.push(Instruction::I32Const(56));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I32WrapI64);
                v.push(Self::wasm_import_call(wasm_idx));
                v.push(Instruction::Drop);
                // tagged Str: (64 << 32) | buffer
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "schnorr-pubkey33" => {
                // (schnorr-pubkey33 sk_bytes) -> 33-byte SEC1 pk (prefix + x) — the
                // cacheable form schnorr-sign-pk consumes. Import:
                //   schnorr_pubkey_bip340_33(sk_ptr, out33_ptr) -> i32
                if a.len() != 1 {
                    return Err("schnorr-pubkey33: need 1 arg (sk)".into());
                }
                let sk = self.expr(&a[0])?;
                let wasm_idx = self.need_wasm_import(
                    "schnorr_pubkey_bip340_33",
                    vec![ValType::I32, ValType::I32],
                    vec![ValType::I32],
                );
                let mut v = Vec::new();
                v.extend(sk);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                let hx_old = self.local_idx("__hx_old");
                v.push(Instruction::I32Const(56));
                v.push(Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalSet(hx_old));
                v.push(Instruction::I32Const(56));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Const(33));
                v.push(Instruction::I64Add);
                v.push(Instruction::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }));
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I32WrapI64);
                v.push(Self::wasm_import_call(wasm_idx));
                v.push(Instruction::Drop);
                // tagged Str: (33 << 32) | buffer
                v.push(Instruction::I64Const(33));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(hx_old));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "near/p256_verify" => {
                if a.len() != 3 {
                    return Err("near/p256_verify: need 3 args (sig, msg, pk)".into());
                }
                // (near/p256_verify signature message public_key) → bool
                // NEAR host: p256_verify(sig_len, sig_ptr, msg_len, msg_ptr, pk_len, pk_ptr) → u64 — idx 55
                // sig: 64 bytes (r||s), msg: prehashed digest, pk: 33 bytes (compressed SEC1)
                // ⚠ Requires protocol 85+ (p256_verify_host_fn). Fails with "unknown import" on older protocols.
                eprintln!("⚠️  near/p256_verify requires protocol 85+ (p256_verify_host_fn). Will fail on older protocols.");
                let sig = self.expr(&a[0])?;
                let msg = self.expr(&a[1])?;
                let pk = self.expr(&a[2])?;
                let sig_i = self.local_idx("__p256_sig");
                let msg_i = self.local_idx("__p256_msg");
                let pk_i = self.local_idx("__p256_pk");
                let mut v = Vec::new();
                // Evaluate each arg exactly once, save raw (len<<32)|ptr
                v.extend(sig);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(sig_i));
                v.extend(msg);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(msg_i));
                v.extend(pk);
                v.extend(self.emit_untag());
                v.push(Instruction::LocalSet(pk_i));
                // Money-safety guard: the NEAR host TRAPS (P256VerifyInvalidInput)
                // when sig != 64 B or pk != 33 B — one malformed-length input
                // aborts the whole contract call. Fail closed (yield 0) instead,
                // matching ed25519_verify's graceful reject. Message may be any
                // length (its content is checked by the host).
                // Block($done: result i64) — the guard yields tagged 0 as the
                // VALUE of this subexpression, so callers like
                // `(if (= 1 (near/p256_verify …)) …)` keep working.
                v.push(Instruction::Block(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(64));
                v.push(Instruction::I64Ne);
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::I64Const(33));
                v.push(Instruction::I64Ne);
                v.push(Instruction::I32Or);
                v.push(Instruction::If(BlockType::Empty));
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_num());
                v.push(Instruction::Br(1)); // to $done end, carrying tagged 0
                v.push(Instruction::End);
                // sig (param0, param1)
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // sig_len
                v.push(Instruction::LocalGet(sig_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // sig_ptr
                                                    // msg (param2, param3)
                v.push(Instruction::LocalGet(msg_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // msg_len
                v.push(Instruction::LocalGet(msg_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // msg_ptr
                                                    // pk (param4, param5)
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // pk_len
                v.push(Instruction::LocalGet(pk_i));
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // pk_ptr
                v.push(Self::host_call(55)); // p256_verify — returns u64 directly (1=valid, 0=invalid)
                                             // Tag result as Num
                v.extend(self.emit_tag_num());
                v.push(Instruction::End); // $done — one tagged i64 on stack
                Ok(v)
            }
            "near/random_seed" => self.read_to_register(23, a),
            "near/keccak512" => {
                if a.len() != 1 {
                    return Err("near/keccak512: need 1 args (msg)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // data_len
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // data_ptr
                v.push(Instruction::I64Const(0)); // register_id=0
                v.push(Self::host_call(52));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::I64Const(TEMP_MEM));
                v.push(Self::host_call(0)); // read_register
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::I64Const(TEMP_MEM));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "near/ripemd160" => {
                if a.len() != 1 {
                    return Err("near/ripemd160: need 1 args (msg)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU); // data_len
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U); // data_ptr
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(53));
                // ALIASING FIX (2026-09-02, found by bls_msig): reading the
                // register straight into TEMP_MEM returns a POINTER that the
                // next register-writing host call overwrites — two live
                // results alias (sigma showed apk's bytes). Copy to a fresh
                // runtime-heap buffer instead (call_near_iter.rs pattern).
                let bls_len = self.local_idx("__bls_rlen");
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                v.push(Instruction::LocalSet(bls_len));
                let bls_buf = self.local_idx("__bls_rbuf");
                v.extend(self.emit_rtheap_alloc(bls_buf, bls_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(bls_buf));
                v.push(Self::host_call(0)); // read_register(0, buf)
                v.push(Instruction::LocalGet(bls_len));
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64Shl);
                v.push(Instruction::LocalGet(bls_buf));
                v.push(Instruction::I64Or);
                v.extend(self.emit_tag_str());
                Ok(v)
            }
            "near/ecrecover" => {
                if a.len() != 4 && a.len() != 5 {
                    return Err(
                        "near/ecrecover: need 4 args (hash, sig, v, malleability); 5th (s) ignored"
                            .into(),
                    );
                }
                let hash = self.expr(&a[0])?;
                let sig = self.expr(&a[1])?;
                let v_val = self.expr(&a[2])?;
                let malleability = self.expr(&a[3])?;
                let mut vv = Vec::new();
                vv.extend(hash.clone());
                vv.extend(self.emit_untag());
                vv.push(Instruction::I64Const(32));
                vv.push(Instruction::I64ShrU);
                vv.extend(hash);
                vv.extend(self.emit_untag());
                vv.push(Instruction::I32WrapI64);
                vv.push(Instruction::I64ExtendI32U);
                vv.extend(sig.clone());
                vv.extend(self.emit_untag());
                vv.push(Instruction::I64Const(32));
                vv.push(Instruction::I64ShrU);
                vv.extend(sig);
                vv.extend(self.emit_untag());
                vv.push(Instruction::I32WrapI64);
                vv.push(Instruction::I64ExtendI32U);
                vv.extend(v_val);
                vv.extend(self.emit_untag()); // v: tagged num -> raw i64 host arg
                vv.extend(malleability);
                vv.extend(self.emit_untag()); // malleability: tagged num -> raw
                vv.push(Instruction::I64Const(0)); // register_id
                vv.push(Self::host_call(54));
                vv.extend(self.emit_tag_num());
                Ok(vv)
            }
            "near/ecrecover_pk" => {
                // (near/ecrecover_pk hash sig v malleability) -> Str
                //   65-byte uncompressed recovered pubkey (binary string), or
                //   "" when the signature does not verify. Unlike near/ecrecover
                //   (which discards the pubkey and returns only the 0/1 flag),
                //   this reads register 0 — the address-recovery form VAA /
                //   guardian verification needs: addr = keccak256(pk[1..65])[12..32].
                if a.len() != 4 {
                    return Err(
                        "near/ecrecover_pk: need 4 args (hash, sig, v, malleability)".into(),
                    );
                }
                let hash = self.expr(&a[0])?;
                let sig = self.expr(&a[1])?;
                let v_val = self.expr(&a[2])?;
                let malleability = self.expr(&a[3])?;
                let mut vv = Vec::new();
                vv.extend(hash.clone());
                vv.extend(self.emit_untag());
                vv.push(Instruction::I64Const(32));
                vv.push(Instruction::I64ShrU); // hash_len
                vv.extend(hash);
                vv.extend(self.emit_untag());
                vv.push(Instruction::I32WrapI64);
                vv.push(Instruction::I64ExtendI32U); // hash_ptr
                vv.extend(sig.clone());
                vv.extend(self.emit_untag());
                vv.push(Instruction::I64Const(32));
                vv.push(Instruction::I64ShrU); // sig_len
                vv.extend(sig);
                vv.extend(self.emit_untag());
                vv.push(Instruction::I32WrapI64);
                vv.push(Instruction::I64ExtendI32U); // sig_ptr
                vv.extend(v_val);
                vv.extend(self.emit_untag()); // v: tagged num -> raw i64 host arg
                vv.extend(malleability);
                vv.extend(self.emit_untag()); // malleability: tagged num -> raw
                vv.push(Instruction::I64Const(0)); // register_id
                vv.push(Self::host_call(54)); // ecrecover -> 0/1 (i64)
                                              // branch on success; publish pubkey-or-empty into __ec_pk
                let pk_l = self.local_idx("__ec_pk");
                vv.push(Instruction::I64Const(1));
                vv.push(Instruction::I64Eq);
                // heap-allocate the pubkey destination BEFORE the call so the
                // host writes the recovered key straight to stable memory
                let hp2 = self.local_idx("__ec_hp");
                vv.extend(self.emit_heap_bump(128));
                vv.push(Instruction::LocalSet(hp2));
                // re-push v/malleability? no — args already pushed; we bumped
                // the stack after args. ecrecover must be called with register
                // write target fixed AFTER bump, so re-order: store bump local
                vv.push(Instruction::If(wasm_encoder::BlockType::Empty));
                // success: read_register(0, heap); register_len(0); pack+tag
                vv.push(Instruction::I64Const(0));
                vv.push(Instruction::LocalGet(hp2));
                vv.push(Self::host_call(0));
                vv.push(Instruction::I64Const(0));
                vv.push(Self::host_call(1)); // len
                vv.push(Instruction::I64Const(32));
                vv.push(Instruction::I64Shl);
                vv.push(Instruction::LocalGet(hp2));
                vv.push(Instruction::I64Or);
                vv.extend(self.emit_tag_str());
                vv.push(Instruction::LocalSet(pk_l));
                vv.push(Instruction::Else);
                // failure: empty string (len 0 << 32 | ptr 0), tagged Str
                vv.push(Instruction::I64Const(0));
                vv.extend(self.emit_tag_str());
                vv.push(Instruction::LocalSet(pk_l));
                vv.push(Instruction::End);
                vv.push(Instruction::LocalGet(pk_l));
                Ok(vv)
            }
            "near/alt_bn128_g1_multiexp" => {
                if a.len() != 1 {
                    return Err("near/alt_bn128_g1_multiexp: need 1 args (pairs)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); invalid input is a
                // HOST ERROR (AltBn128InvalidInput) → trap, like the chain
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(56));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                Ok(v)
            }
            "near/alt_bn128_g1_sum" => {
                if a.len() != 1 {
                    return Err("near/alt_bn128_g1_sum: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); invalid input is a
                // HOST ERROR (AltBn128InvalidInput) → trap, like the chain
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(57));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                Ok(v)
            }
            "near/alt_bn128_pairing_check" => {
                if a.len() != 1 {
                    return Err("near/alt_bn128_pairing_check: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr) → i64; 1 = product of pairings
                // is the GT identity (pairing holds), 0 otherwise. Invalid
                // input is a HOST ERROR → trap, like the chain.
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Self::host_call(58));
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/bls12381_p1_sum" => {
                if a.len() != 1 {
                    return Err("near/bls12381_p1_sum: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(59));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_p2_sum" => {
                if a.len() != 1 {
                    return Err("near/bls12381_p2_sum: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(60));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_g1_multiexp" => {
                if a.len() != 1 {
                    return Err("near/bls12381_g1_multiexp: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(61));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_g2_multiexp" => {
                if a.len() != 1 {
                    return Err("near/bls12381_g2_multiexp: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(62));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_map_fp_to_g1" => {
                if a.len() != 1 {
                    return Err("near/bls12381_map_fp_to_g1: need 1 args (fp element)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(63));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_map_fp2_to_g2" => {
                if a.len() != 1 {
                    return Err("near/bls12381_map_fp2_to_g2: need 1 args (fp2 element)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(64));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_pairing_check" => {
                if a.len() != 1 {
                    return Err("near/bls12381_pairing_check: need 1 args (data buffer)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr) -> u64: 0 identity, 1 bad
                // point, 2 non-identity. Map to TS: 1 = valid, 0 = else.
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Self::host_call(65));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.push(Instruction::I64Const(1));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.push(Instruction::End);
                v.extend(self.emit_tag(0));
                Ok(v)
            }
            "near/bls12381_p1_decompress" => {
                if a.len() != 1 {
                    return Err("near/bls12381_p1_decompress: need 1 args (compressed g1)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(66));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "near/bls12381_p2_decompress" => {
                if a.len() != 1 {
                    return Err("near/bls12381_p2_decompress: need 1 args (compressed g2)".into());
                }
                let data = self.expr(&a[0])?;
                let mut v = Vec::new();
                // (len, ptr) of the hex string
                let h_len = self.local_idx("__bls_hlen");
                v.extend(data.clone());
                v.extend(self.emit_untag());
                v.push(Instruction::I64Const(32));
                v.push(Instruction::I64ShrU);
                v.push(Instruction::LocalSet(h_len));
                let h_ptr = self.local_idx("__bls_hptr");
                v.extend(data);
                v.extend(self.emit_untag());
                v.push(Instruction::I32WrapI64);
                v.push(Instruction::I64ExtendI32U);
                v.push(Instruction::LocalSet(h_ptr));
                // hex → binary on runtime heap (NEAR hosts speak binary)
                let b_len = self.local_idx("__bls_blen");
                let b_ptr = self.local_idx("__bls_bptr");
                v.extend(self.emit_hex_decode_to_heap(h_len, h_ptr, b_len, b_ptr));
                // host(value_len, value_ptr, rid=0); ret 0 = ok
                v.push(Instruction::LocalGet(b_len));
                v.push(Instruction::LocalGet(b_ptr));
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(67));
                let ret = self.local_idx("__bls_ret");
                v.push(Instruction::LocalSet(ret));
                // register 0 → (r_len, r_ptr) → hex-encoded tagged string
                v.push(Instruction::I64Const(0));
                v.push(Self::host_call(1)); // register_len(0)
                let r_len = self.local_idx("__bls_rlen");
                v.push(Instruction::LocalSet(r_len));
                let r_ptr = self.local_idx("__bls_rptr");
                v.extend(self.emit_rtheap_alloc(r_ptr, r_len));
                v.push(Instruction::I64Const(0));
                v.push(Instruction::LocalGet(r_ptr));
                v.push(Self::host_call(0)); // read_register(0, r_ptr)
                                            // ret != 0 (invalid input/point) → empty string; callers
                                            // gate on length
                v.push(Instruction::LocalGet(ret));
                v.push(Instruction::I64Eqz);
                v.push(Instruction::If(wasm_encoder::BlockType::Result(
                    wasm_encoder::ValType::I64,
                )));
                v.extend(self.emit_hex_encode_to_str(r_len, r_ptr));
                v.push(Instruction::Else);
                v.push(Instruction::I64Const(0));
                v.extend(self.emit_tag_str());
                v.push(Instruction::End);
                Ok(v)
            }
            "ed25519-verify" => {
                // (ed25519-verify sig_hex msg_hex pk_hex) -> int (1/0)
                // Hex-string spelling (matches the TS near.ed25519Verify API).
                // Compile-time hex decode: hex string literals -> raw bytes in
                // the data section — mirrors near/schnorr_verify. The raw
                // byte-string spelling stays on near/ed25519_verify.
                // Real host ABI (idx 24):
                //   (sig_len, sig_ptr, msg_len, msg_ptr, pk_len, pk_ptr) -> i64
                if a.len() != 3 {
                    return Err("ed25519-verify: need 3 args (sig_hex, msg_hex, pk_hex)".into());
                }
                let mut bufs: [u32; 3] = [0; 3];
                let mut lens: [u32; 3] = [0; 3];
                for (i, arg) in a.iter().enumerate().take(3) {
                    let hex_str = match arg {
                        LispVal::Str(s) => s.clone(),
                        _ => return Err(format!(
                            "ed25519-verify arg {} must be a string literal (hex), got {:?} — decode runtime values with hex-decode and use near/ed25519_verify",
                            i, arg
                        )),
                    };
                    let bytes = hex_decode(&hex_str)
                        .map_err(|e| format!("ed25519-verify: invalid hex in arg {}: {}", i, e))?;
                    lens[i] = bytes.len() as u32;
                    bufs[i] = self.alloc_data(&bytes);
                }
                let mut v = Vec::new();
                v.push(Instruction::I64Const(lens[0] as i64)); // sig_len
                v.push(Instruction::I64Const(bufs[0] as i64)); // sig_ptr
                v.push(Instruction::I64Const(lens[1] as i64)); // msg_len
                v.push(Instruction::I64Const(bufs[1] as i64)); // msg_ptr
                v.push(Instruction::I64Const(lens[2] as i64)); // pk_len
                v.push(Instruction::I64Const(bufs[2] as i64)); // pk_ptr
                self.need_host(24); // registers ed25519_verify trampoline (compile.rs filters by host_needed)
                v.push(Self::host_call(24)); // ed25519_verify — 1=valid, 0=invalid
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            "near/schnorr_verify" => {
                // (near/schnorr_verify pk_hex sig_hex msg_hex) -> int
                // Compile-time hex decode: hex string literals -> raw bytes in data section.
                // Returns tagged Num 1 (valid) or 0 (invalid).
                let wasm_idx = self.need_wasm_import(
                    "schnorr_verify_bip340",
                    vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                    vec![ValType::I32],
                );
                // Hex-decode each arg at compile time, alloc in data section
                let mut bufs: [u32; 3] = [0; 3];
                let mut msg_len = 0u32;
                for (i, arg) in a.iter().enumerate().take(3) {
                    let hex_str = match arg {
                        LispVal::Str(s) => s.clone(),
                        _ => {
                            return Err(format!(
                                "near/schnorr_verify arg {} must be a string literal, got {:?}",
                                i, arg
                            ))
                        }
                    };
                    let bytes = hex_decode(&hex_str).map_err(|e| {
                        format!("near/schnorr_verify: invalid hex in arg {}: {}", i, e)
                    })?;
                    if i == 2 {
                        msg_len = bytes.len() as u32;
                    }
                    let offset = self.alloc_data(&bytes);
                    bufs[i] = offset;
                }
                let mut v = Vec::new();
                v.push(Instruction::I32Const(bufs[0] as i32));
                v.push(Instruction::I32Const(bufs[1] as i32));
                v.push(Instruction::I32Const(bufs[2] as i32));
                v.push(Instruction::I32Const(msg_len as i32));
                v.push(Self::wasm_import_call(wasm_idx));
                v.push(Instruction::I64ExtendI32S);
                v.extend(self.emit_tag_num());
                Ok(v)
            }
            _ => Err("__not_handled__".into()),
        }
    }
}
